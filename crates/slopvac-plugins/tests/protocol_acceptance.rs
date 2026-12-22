//! The protocol acceptance corpus (bead slopvac-8l4.9.216.2).
//!
//! Every case in `tests/fixtures/protocol-acceptance/` is one file of raw bytes, `<name>.bin`,
//! and a sidecar `<name>.json` that says what a conforming reader does with it and quotes the
//! sentence of `docs/contract/plugin-protocol.md` the case comes from. The cases are derived
//! from the contract text and the schema, not from the code. `tests/fixtures/protocol-acceptance-map.md`
//! maps contract sentence to case.
//!
//! # Sidecar
//!
//! - `kind`: `frame` (a byte stream read frame by frame), `message` (one frame body: strict
//!   JSON, then the JSON-RPC envelope), `reply:<hook-kind>` (the `result` of a response to that
//!   hook's request, read through the typed validators), `reply:error` (an error object),
//!   `reply:initialize` (an `InitializeResult` the host takes through its handshake, `check_reply` included), `declaration` (a manifest `PluginDeclaration`)
//!   or `path:document` / `path:resolve` (the path rules of section 8).
//! - `expect`: `accept` or `refuse`. `refuse` names the `code` the contract gives. `accept` may
//!   name a `value`, the detail the reader reports (see [`Outcome`]). The contract and the host
//!   agree on every case: a case where they differ is settled in the host or in the contract
//!   text before it lands, so `the_corpus_is_well_formed` refuses any other `expect`,
//!   `host-disagrees` included.
//! - `contract`: the quoted contract sentence or section.
//! - Optional inputs: `limit` (the body limit of a `frame` case), `append_spaces` (pads the file
//!   so a large body needs no large fixture), and `request` (`text`, `findings`, `documents`,
//!   `items`, `byte_length`, `root`, `stdin`) for the cases that need the request they answer.
//!
//! # Two readers
//!
//! A reader implements [`ProtocolReader`]: one `read` per case, bytes in, [`Outcome`] out. Every
//! case runs through the host ([`HostReader`]) and, where the core owns the rules, through the
//! `slopvac-plugin` core alone ([`CoreReader`]). A case fails when either reader leaves its
//! `expect` and `code`. The code is an umbrella, so the host's text for each case is pinned as
//! well: `tests/fixtures/protocol-acceptance-host-text/<area>.txt` holds one golden line per
//! host-read case, recorded from the host before the core existed, and a case fails when the
//! host's outcome or text differs from it. [`SHARED_KINDS`] go through both,
//! [`CORE_ONLY_KINDS`] through the core, and [`HOST_ONLY_KINDS`] through the host until bead
//! `slopvac-8l4.9.216.19` moves their validators to the core. A kind in none of the lists fails
//! `the_corpus_is_well_formed`, so no case drops out of either run.
#![cfg(unix)]

#[expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use slopvac_extract::{BinaryFormat, Reply};
use slopvac_plugins::frame::{FrameError, read_frame};
use slopvac_plugins::hooks::{
    CompleteItem, CompleteRequest, Document, Finding, FindingsDocument, ProviderTask, Span,
    parse_error_object, plugin_path, resolve_in_root,
};
use slopvac_plugins::host::check_envelope_for_fuzzing;
use slopvac_plugins::protocol::{FeatureSet, HookDecl, PluginDeclaration};
use slopvac_plugins::{Plugin, PluginError, PluginSpec, strict};

/// What a reader makes of one case.
///
/// `Refuse` carries the stable `slopvac_code` of the refusal. A framing error, a strict-JSON
/// failure and a bad envelope are all `plugin-protocol-violation`; a result that breaks its
/// schema or a rule such as span bounds is `plugin-output-invalid`; a per-document error is the
/// code of that error. `Accept` carries a detail only where a case checks one: the number of
/// frames read, a per-document summary (`d1=ok,d2=<code>`) for a request of several documents, or
/// the path a plugin sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The reader takes the bytes as valid.
    Accept(Option<String>),
    /// The reader refuses the bytes, under this code.
    Refuse(String),
}

/// One corpus case, as loaded from disk.
pub struct Case {
    /// The file stem.
    pub name: String,
    /// The sidecar.
    pub meta: Value,
    /// The raw bytes, after `append_spaces`.
    pub bytes: Vec<u8>,
}

impl Case {
    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn kind(&self) -> &str {
        self.meta["kind"].as_str().expect("kind")
    }

    fn request(&self) -> &Value {
        &self.meta["request"]
    }
}

/// A reader of protocol bytes: the boundary the corpus tests through.
pub trait ProtocolReader {
    /// Start whatever the reader needs before its first case, so a case's own time is not the
    /// start-up's. The default does nothing.
    fn prepare(&mut self) {}

    /// Read the bytes of `case` as its `kind` says, and report the structured outcome.
    fn read(&mut self, case: &Case) -> Outcome;
}

/// The case kinds that the core reads, and so both readers read.
const SHARED_KINDS: &[&str] = &["frame", "message", "reply:error"];

/// The case kinds that only the core reads: the host's own requests, which a plugin reads. The
/// host's side of section 6 has host tests (see the map).
const CORE_ONLY_KINDS: &[&str] = &["requests"];

/// The case kinds whose validators stay in the host until bead `slopvac-8l4.9.216.19` moves the
/// per-hook validators, the wire types and the manifest and path checks to the core.
const HOST_ONLY_KINDS: &[&str] = &[
    "declaration",
    "path:document",
    "path:resolve",
    "reply:binary-extractor",
    "reply:extractor",
    "reply:fixer",
    "reply:initialize",
    "reply:provider",
    "reply:recipe",
    "reply:reporter",
    "reply:scorer",
    "reply:tagger",
];

/// The readers a case of `kind` goes through: (host, core).
fn readers_of(kind: &str) -> Option<(bool, bool)> {
    if SHARED_KINDS.contains(&kind) {
        Some((true, true))
    } else if CORE_ONLY_KINDS.contains(&kind) {
        Some((false, true))
    } else if HOST_ONLY_KINDS.contains(&kind) {
        Some((true, false))
    } else {
        None
    }
}

const VIOLATION: &str = "plugin-protocol-violation";
const OUTPUT_INVALID: &str = "plugin-output-invalid";
/// The 16 MiB default body limit, which is what a frame case reads under unless it says otherwise.
const DEFAULT_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct HostReader {
    replay: Option<Replay>,
    root: Option<Root>,
}

/// A running replay plugin and the file that holds its next answer.
struct Replay {
    plugin: Plugin,
    answer: PathBuf,
    _dir: tempfile::TempDir,
}

/// A project root with one symlink that stays inside and one that leaves it.
struct Root {
    root: PathBuf,
    _dir: tempfile::TempDir,
}

fn code_of(e: &PluginError) -> String {
    e.slopvac_code().to_owned()
}

fn refuse(e: &PluginError) -> Outcome {
    note(e);
    Outcome::Refuse(code_of(e))
}

thread_local! {
    /// The host's own text for the case being read: each refusal, error object and failure
    /// the host reports, in order. [`run_areas`] takes it after each host read.
    static HOST_TEXT: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Record a text the host gave for the current case.
fn note(text: impl std::fmt::Display) {
    HOST_TEXT.with(|t| t.borrow_mut().push(text.to_string()));
}

/// The texts recorded since the last call.
fn take_notes() -> Vec<String> {
    HOST_TEXT.with(|t| std::mem::take(&mut *t.borrow_mut()))
}

/// An error object as the host reads it: number, reported code, message, the plugin's own code
/// and `data`.
fn rpc_text(rpc: &slopvac_plugins::RpcError) -> String {
    format!(
        "{} {} {:?} {:?} {}",
        rpc.code,
        rpc.code_name(),
        rpc.message,
        rpc.plugin_code,
        rpc.data
    )
}

/// The host goldens of `area`: one line per host-read case, `<case>\t<outcome>\t<texts>`, so
/// a change of host text or refusal rule shows even where the code stays the same. The goldens
/// were recorded from the host before the core existed; `PROTOCOL_ACCEPTANCE_BLESS=1` rewrites
/// them.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn check_host_goldens(area: &str, lines: &[String], failures: &mut Vec<String>) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/protocol-acceptance-host-text")
        .join(format!("{area}.txt"));
    let got = lines.join("\n") + "\n";
    if std::env::var_os("PROTOCOL_ACCEPTANCE_BLESS").is_some() {
        fs::create_dir_all(path.parent().expect("parent")).expect("golden dir");
        fs::write(&path, &got).expect("write golden");
        return;
    }
    let want = fs::read_to_string(&path).unwrap_or_default();
    let want: BTreeSet<&str> = want.lines().collect();
    let got: BTreeSet<&str> = got.lines().collect();
    for line in want.difference(&got) {
        failures.push(format!("{area} host golden lost: {line}"));
    }
    for line in got.difference(&want) {
        failures.push(format!("{area} host golden new: {line}"));
    }
}

impl ProtocolReader for HostReader {
    fn prepare(&mut self) {
        self.replay();
    }

    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn read(&mut self, case: &Case) -> Outcome {
        let kind = case.kind();
        match kind {
            "frame" => read_frames(case),
            "message" => read_message(&case.bytes),
            "reply:error" => read_error_object(&case.bytes),
            "reply:initialize" => handshake(&case.bytes),
            "declaration" => declaration(&case.bytes),
            "path:document" => document_path(case),
            "path:resolve" => self.resolve(case),
            _ => {
                let hook = kind.strip_prefix("reply:").expect("a known kind");
                self.hook_reply(hook, case)
            }
        }
    }
}

/// The `slopvac-plugin` core alone: its codec, strict reader, envelope check, error object,
/// code table and in-flight table, with no host type in the way.
struct CoreReader;

impl ProtocolReader for CoreReader {
    #[expect(clippy::panic, reason = "test code: a panic is a failed test")]
    fn read(&mut self, case: &Case) -> Outcome {
        match case.kind() {
            "frame" => core_frames(case),
            "message" => match slopvac_plugin::parse_strict(&case.bytes).map(|v| {
                slopvac_plugin::read_envelope(&v, &slopvac_plugin::Overflow::default()).map(drop)
            }) {
                Ok(Ok(())) => Outcome::Accept(None),
                Ok(Err(_)) | Err(_) => Outcome::Refuse(VIOLATION.into()),
            },
            "reply:error" => {
                let Ok(v) = slopvac_plugin::parse_strict(&case.bytes) else {
                    return Outcome::Refuse(VIOLATION.into());
                };
                match slopvac_plugin::parse_error_object(&v) {
                    Ok(e) => {
                        Outcome::Accept(Some(slopvac_plugin::rpc_code_name(e.code).to_owned()))
                    }
                    Err(_) => Outcome::Refuse(OUTPUT_INVALID.into()),
                }
            }
            "requests" => core_requests(case),
            other => panic!("the core reads no {other} case"),
        }
    }
}

#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
fn core_frames(case: &Case) -> Outcome {
    let limit = case.meta["limit"]
        .as_u64()
        .map_or(DEFAULT_LIMIT, |l| usize::try_from(l).expect("limit"));
    let mut r = BufReader::new(&case.bytes[..]);
    let mut bodies = Vec::new();
    loop {
        match slopvac_plugin::read_frame(&mut r, limit) {
            Ok(Some(body)) => bodies.push(describe_body(&body)),
            Ok(None) => {
                return Outcome::Accept(Some(format!(
                    "frames={} bodies={}",
                    bodies.len(),
                    bodies.join(",")
                )));
            }
            Err(slopvac_plugin::FrameError::Framing(_)) => {
                return Outcome::Refuse(VIOLATION.into());
            }
            Err(e) => panic!("{e}"),
        }
    }
}

/// The plugin side of section 6: the host's frames read through the core's in-flight table under
/// the case's `maxInFlight`, with handlers that never return. A host fault is a refusal, and it
/// must be the over-`maxInFlight` fault; otherwise the value lists the ids a cancel answered at
/// once, `cancelled=<id>,...`, and then the ids refused with `invalid-request`,
/// ` invalid=<id>,...`, when there are any.
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
fn core_requests(case: &Case) -> Outcome {
    let max = usize::try_from(case.meta["max_in_flight"].as_u64().expect("max_in_flight"))
        .expect("max_in_flight");
    let mut table = slopvac_plugin::InFlight::new(max);
    let mut cancelled = Vec::new();
    let mut invalid = Vec::new();
    let mut running = Vec::new();
    let mut r = BufReader::new(&case.bytes[..]);
    loop {
        let body = match slopvac_plugin::read_frame(&mut r, DEFAULT_LIMIT) {
            Ok(Some(body)) => body,
            Ok(None) => {
                let mut value = format!("cancelled={}", cancelled.join(","));
                if !invalid.is_empty() {
                    value = format!("{value} invalid={}", invalid.join(","));
                }
                return Outcome::Accept(Some(value));
            }
            Err(slopvac_plugin::FrameError::Framing(_)) => {
                return Outcome::Refuse(VIOLATION.into());
            }
            Err(e) => panic!("{e}"),
        };
        let msg = slopvac_plugin::parse_strict(&body).expect("a host message");
        let method = msg["method"]
            .as_str()
            .expect("a host request or notification");
        if method == "$/cancelRequest" {
            let id = msg["params"]["id"].as_u64().expect("cancelled id");
            if let Some(answer) = table.cancel(id).expect("under the cancelled-running bound") {
                cancelled.push(answer.id.to_string());
            }
        } else if let Some(id) = msg["id"].as_u64() {
            match table.admit(id) {
                Ok(ticket) => running.push(ticket),
                Err(slopvac_plugin::Refusal::IdPending { id }) => invalid.push(id.to_string()),
                Err(slopvac_plugin::Refusal::Fault(fault)) => {
                    assert_eq!(fault, slopvac_plugin::HostFault::OverMaxInFlight { max });
                    return Outcome::Refuse(VIOLATION.into());
                }
                Err(e) => panic!("{e}"),
            }
        }
    }
}

#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
fn read_frames(case: &Case) -> Outcome {
    let limit = case.meta["limit"]
        .as_u64()
        .map_or(DEFAULT_LIMIT, |l| usize::try_from(l).expect("limit"));
    let mut r = BufReader::new(&case.bytes[..]);
    let mut bodies = Vec::new();
    loop {
        match read_frame(&mut r, limit) {
            Ok(Some(body)) => bodies.push(describe_body(&body)),
            Ok(None) => {
                return Outcome::Accept(Some(format!(
                    "frames={} bodies={}",
                    bodies.len(),
                    bodies.join(",")
                )));
            }
            Err(e @ FrameError::Framing(_)) => {
                note(&e);
                return Outcome::Refuse(VIOLATION.into());
            }
            Err(e @ FrameError::Io(_)) => panic!("{e}"),
        }
    }
}

/// One frame body as `<length>:<hex>`; a body over 64 bytes keeps its first 32 and last 16.
fn describe_body(body: &[u8]) -> String {
    let hex = |b: &[u8]| {
        b.iter()
            .flat_map(|x| [x >> 4, x & 15])
            .map(|n| char::from_digit(u32::from(n), 16).unwrap_or('?'))
            .collect::<String>()
    };
    if body.len() <= 64 {
        format!("{}:{}", body.len(), hex(body))
    } else {
        format!(
            "{}:{}..{}",
            body.len(),
            hex(&body[..32]),
            hex(&body[body.len() - 16..])
        )
    }
}

fn read_message(bytes: &[u8]) -> Outcome {
    match strict::parse(bytes).map(|v| check_envelope_for_fuzzing(&v)) {
        Ok(Ok(())) => Outcome::Accept(None),
        Ok(Err(e)) | Err(e) => {
            note(e);
            Outcome::Refuse(VIOLATION.into())
        }
    }
}

fn read_error_object(bytes: &[u8]) -> Outcome {
    let v = match strict::parse(bytes) {
        Ok(v) => v,
        Err(e) => {
            note(e);
            return Outcome::Refuse(VIOLATION.into());
        }
    };
    match parse_error_object(&v) {
        Ok(rpc) => {
            note(rpc_text(&rpc));
            Outcome::Accept(Some(rpc.code_name().to_owned()))
        }
        Err(e) => refuse(&e),
    }
}

fn declaration(bytes: &[u8]) -> Outcome {
    let v = match strict::parse(bytes) {
        Ok(v) => v,
        Err(e) => {
            note(e);
            return Outcome::Refuse(VIOLATION.into());
        }
    };
    match PluginDeclaration::from_json(&v) {
        Ok(_) => Outcome::Accept(None),
        Err(e) => {
            note(e);
            Outcome::Refuse(OUTPUT_INVALID.into())
        }
    }
}

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn document_path(case: &Case) -> Outcome {
    let req = case.request();
    let root = Path::new(req["root"].as_str().unwrap_or("/project"));
    let path = String::from_utf8(case.bytes.clone()).expect("utf-8 path");
    let given = (!req["stdin"].as_bool().unwrap_or(false)).then(|| PathBuf::from(&path));
    Outcome::Accept(Some(plugin_path(root, given.as_deref())))
}

/// A summary of per-document outcomes: `d1=ok,d2=<code>`.
fn summary<T>(rows: impl IntoIterator<Item = (String, Result<T, String>)>) -> Outcome {
    let rows: Vec<_> = rows
        .into_iter()
        .map(|(id, r)| (id, r.map_or_else(|c| c, |_| "ok".to_owned())))
        .collect();
    match rows.as_slice() {
        [(_, one)] if one == "ok" => Outcome::Accept(None),
        [(_, one)] => Outcome::Refuse(one.clone()),
        many => Outcome::Accept(Some(
            many.iter()
                .map(|(id, s)| format!("{id}={s}"))
                .collect::<Vec<_>>()
                .join(","),
        )),
    }
}

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn ids(case: &Case, key: &str, default: &str) -> Vec<String> {
    case.request()[key].as_array().map_or_else(
        || vec![default.to_owned()],
        |a| {
            a.iter()
                .map(|v| v.as_str().expect("id").to_owned())
                .collect()
        },
    )
}

fn documents(case: &Case) -> Vec<Document> {
    let text = case.request()["text"].as_str().unwrap_or("hello");
    ids(case, "documents", "d1")
        .into_iter()
        .map(|id| Document {
            id,
            media_type: None,
            path: None,
            text: text.to_owned(),
        })
        .collect()
}

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn findings_documents(case: &Case) -> Vec<FindingsDocument> {
    let spans = case.request()["findings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    documents(case)
        .into_iter()
        .map(|document| FindingsDocument {
            findings: spans
                .iter()
                .map(|s| Finding {
                    message: "m".into(),
                    rule: "p.r".into(),
                    severity: "warning".into(),
                    span: Span {
                        start: s[0].as_u64().expect("start"),
                        end: s[1].as_u64().expect("end"),
                    },
                })
                .collect(),
            document,
        })
        .collect()
}

impl HostReader {
    /// The replay plugin, started on first use and again after a call that ended it.
    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn replay(&mut self) -> &mut Replay {
        self.replay.get_or_insert_with(|| {
            let (dir, spec) = replay_spec(None);
            let answer = dir.path().join("answer");
            let plugin =
                Plugin::start(&spec, &common::cfg(), &common::Allow).expect("replay plugin");
            Replay {
                plugin,
                answer,
                _dir: dir,
            }
        })
    }

    #[expect(
        clippy::expect_used,
        clippy::panic,
        reason = "test code: a panic is a failed test"
    )]
    fn hook_reply(&mut self, hook: &str, case: &Case) -> Outcome {
        let replay = self.replay();
        fs::write(&replay.answer, &case.bytes).expect("answer");
        let p = &replay.plugin;
        let outcome = match hook {
            "tagger" => doc_outcomes(p.tag("main", &documents(case)), |o| o.outcome.map(drop)),
            "extractor" => {
                doc_outcomes(p.extract("main", &documents(case)), |o| o.outcome.map(drop))
            }
            "fixer" => doc_outcomes(p.fix("main", &findings_documents(case)), |o| {
                o.outcome.map(drop)
            }),
            "scorer" => doc_outcomes(p.score("main", &findings_documents(case)), |o| {
                o.outcome.map(drop)
            }),
            "reporter" => single(p.render("main", &json!({}), &json!({})).map(drop)),
            "recipe" => single(p.recipe("main", "harness", &json!({})).map(drop)),
            "provider" => {
                let items = ids(case, "items", "i1")
                    .into_iter()
                    .map(|id| CompleteItem {
                        id,
                        instruction: None,
                        text: "t".into(),
                    })
                    .collect();
                let request =
                    CompleteRequest::new(ProviderTask::FactCheck, Some("m".into()), items);
                match p.complete("main", &request) {
                    Ok(entries) => summary(entries.into_iter().enumerate().map(|(i, e)| {
                        (
                            format!("i{}", i + 1),
                            e.map(drop).map_err(|r| {
                                note(rpc_text(&r));
                                r.code_name().to_owned()
                            }),
                        )
                    })),
                    Err(e) => refuse(&e),
                }
            }
            "binary-extractor" => {
                let n = usize::try_from(case.request()["byte_length"].as_u64().unwrap_or(100))
                    .expect("length");
                match p.binary_extract("main", BinaryFormat::Docx, &vec![0; n], None) {
                    Ok(Reply::Failed(f)) => {
                        note(format!("{f:?}"));
                        Outcome::Refuse(f.code().to_owned())
                    }
                    Ok(_) => Outcome::Accept(None),
                    Err(e) => refuse(&e),
                }
            }
            other => panic!("unknown hook kind {other}"),
        };
        // A framing or protocol failure ends the plugin; the next case gets a fresh one.
        if matches!(&outcome, Outcome::Refuse(c) if c == VIOLATION || c == "plugin-exited") {
            self.replay = None;
        }
        outcome
    }

    #[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
    fn resolve(&mut self, case: &Case) -> Outcome {
        let root = self.root.get_or_insert_with(|| {
            let dir = tempfile::tempdir().expect("root");
            let base = dir.path().canonicalize().expect("canonical");
            let root = base.join("project");
            fs::create_dir_all(root.join("inside")).expect("dirs");
            fs::create_dir_all(base.join("outside")).expect("dirs");
            std::os::unix::fs::symlink(base.join("outside"), root.join("out")).expect("link");
            std::os::unix::fs::symlink(root.join("inside"), root.join("in-link")).expect("link");
            Root { root, _dir: dir }
        });
        let rel = String::from_utf8(case.bytes.clone()).expect("utf-8 path");
        match resolve_in_root(&root.root, &rel) {
            Ok(_) => Outcome::Accept(None),
            Err(e) => {
                note(e.replace(&root.root.display().to_string(), "<root>"));
                Outcome::Refuse(OUTPUT_INVALID.into())
            }
        }
    }
}

/// A scratch directory and the spec of a replay plugin in it. With `init`, the plugin answers
/// `initialize` with those raw bytes as the `result`.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn replay_spec(init: Option<&[u8]>) -> (tempfile::TempDir, PluginSpec) {
    let dir = tempfile::tempdir().expect("scratch dir");
    let answer = dir.path().join("answer");
    fs::write(&answer, b"null").expect("answer");
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/protocol-acceptance-plugin.py");
    let mut args = vec![script.display().to_string(), answer.display().to_string()];
    if let Some(bytes) = init {
        let file = dir.path().join("init");
        fs::write(&file, bytes).expect("init");
        args.push(file.display().to_string());
    }
    let spec = PluginSpec {
        name: "replay".into(),
        program: common::python(),
        args,
        cwd: dir.path().to_path_buf(),
        declaration: common::decl_all(),
        path_env: "/usr/bin:/bin".into(),
        env: Vec::new(),
    };
    (dir, spec)
}

/// A manifest that lists exactly what the reply in `bytes` offers, so the handshake outcome
/// shows the reply's own checks and not the manifest match. A reply that does not parse gets
/// the all-hooks manifest.
fn manifest_matching(bytes: &[u8]) -> PluginDeclaration {
    let strings = |v: &Value| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let Ok(reply) = serde_json::from_slice::<Value>(bytes) else {
        return common::decl_all();
    };
    let caps = &reply["capabilities"];
    let hooks = caps["hooks"]
        .as_array()
        .map(|hooks| {
            hooks
                .iter()
                .map(|h| HookDecl {
                    formats: strings(&h["formats"]),
                    ..HookDecl::new(
                        h["kind"].as_str().unwrap_or_default(),
                        h["id"].as_str().unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    PluginDeclaration {
        network: caps["requiresNetwork"].as_bool().unwrap_or(false),
        hooks,
        features: FeatureSet {
            required: strings(&caps["features"]["required"]),
            optional: strings(&caps["features"]["optional"]),
        },
    }
}

/// The handshake itself: the host starts a plugin that answers `initialize` with `bytes`, so
/// decoding and the host's own checks (`check_reply`) both run. Starting is the outcome.
fn handshake(bytes: &[u8]) -> Outcome {
    let (_dir, mut spec) = replay_spec(Some(bytes));
    spec.declaration = manifest_matching(bytes);
    match Plugin::start(&spec, &common::cfg(), &common::Allow) {
        Ok(_plugin) => Outcome::Accept(None),
        Err(e) => refuse(&e.error),
    }
}

fn single<T>(r: Result<T, PluginError>) -> Outcome {
    match r {
        Ok(_) => Outcome::Accept(None),
        Err(e) => refuse(&e),
    }
}

fn doc_outcomes<T>(
    r: Result<Vec<slopvac_plugins::DocOutcome<T>>, PluginError>,
    f: impl Fn(slopvac_plugins::DocOutcome<T>) -> Result<(), PluginError>,
) -> Outcome {
    match r {
        Err(e) => refuse(&e),
        Ok(rows) => summary(rows.into_iter().map(|o| {
            let id = o.id.clone();
            (
                id,
                f(o).map_err(|e| {
                    note(&e);
                    code_of(&e)
                }),
            )
        })),
    }
}

// ---- corpus loading and checks -------------------------------------------------------------

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/protocol-acceptance")
}

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn load(area: &str) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut names: Vec<_> = fs::read_dir(corpus_dir())
        .expect("corpus dir")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    names.sort();
    for path in names {
        let meta: Value = serde_json::from_slice(&fs::read(&path).expect("sidecar")).expect("json");
        if meta["area"] != area {
            continue;
        }
        let name = path
            .file_stem()
            .expect("stem")
            .to_string_lossy()
            .into_owned();
        let mut bytes = fs::read(path.with_extension("bin")).expect("case bytes");
        if let Some(n) = meta["append_spaces"].as_u64() {
            bytes.resize(bytes.len() + usize::try_from(n).expect("pad"), b' ');
        }
        cases.push(Case { name, meta, bytes });
    }
    cases
}

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn spec_matches(outcome: &Outcome, spec: &Value) -> bool {
    match (spec["expect"].as_str().expect("expect"), outcome) {
        ("accept", Outcome::Accept(got)) => spec["value"]
            .as_str()
            .is_none_or(|want| got.as_deref() == Some(want)),
        ("refuse", Outcome::Refuse(code)) => spec["code"].as_str() == Some(code),
        _ => false,
    }
}

/// Run every case of `areas` through the readers its kind names.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn run_areas(areas: &[&str]) {
    let mut host = HostReader::default();
    let mut core = CoreReader;
    let mut failures = Vec::new();
    for area in areas {
        let mut goldens = Vec::new();
        let cases = load(area);
        assert!(!cases.is_empty(), "no cases in area {area}");
        let mut slowest = (std::time::Duration::ZERO, String::new());
        let started = std::time::Instant::now();
        for case in &cases {
            let t = std::time::Instant::now();
            let (on_host, on_core) = readers_of(case.kind()).expect("a listed kind");
            let spec = &case.meta;
            let mut check = |side: &str, reader: &mut dyn ProtocolReader| {
                let got = reader.read(case);
                if !spec_matches(&got, spec) {
                    failures.push(format!(
                        "{area}/{} ({side}): got {got:?}, want {spec}",
                        case.name
                    ));
                }
                got
            };
            if on_host {
                if host.replay.is_none() && case.kind().starts_with("reply:") {
                    host.prepare();
                }
                take_notes();
                let got = check("host", &mut host);
                goldens.push(format!("{}\t{got:?}\t{:?}", case.name, take_notes()));
            }
            if on_core {
                check("core", &mut core);
            }
            slowest = slowest.max((t.elapsed(), case.name.clone()));
        }
        // Timing is reported, never asserted: set PROTOCOL_ACCEPTANCE_TIMING=1 and run with --no-capture.
        if std::env::var_os("PROTOCOL_ACCEPTANCE_TIMING").is_some() {
            #[expect(clippy::print_stderr, reason = "opt-in timing report")]
            {
                eprintln!(
                    "timing {area}: {} cases, {:?} in all, slowest {} at {:?}",
                    cases.len(),
                    started.elapsed(),
                    slowest.1,
                    slowest.0
                );
            }
        }
        if !goldens.is_empty() {
            check_host_goldens(area, &goldens, &mut failures);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The areas that read bytes in this process, one test each.
macro_rules! local_areas {
    ($($test:ident => $area:literal),* $(,)?) => {
        $(#[test] fn $test() { run_areas(&[$area]); })*
    };
}

local_areas! {
    framing => "framing",
    size_cap => "size-cap",
    strict_json => "strict-json",
    envelope => "envelope",
    errors => "errors",
    in_flight => "in-flight",
}

/// The areas that run hook replies through the replay plugin share one plugin process, so its
/// start-up is paid once.
const REPLY_AREAS: &[&str] = &[
    "absent-null",
    "binary-shapes",
    "fixer-envelope",
    "id-echo",
    "ignored-fields",
    "paths",
    "score-range",
    "shapes",
    "spans",
];

#[test]
fn hook_replies() {
    run_areas(REPLY_AREAS);
}

const LOCAL_AREAS: &[&str] = &[
    "framing",
    "size-cap",
    "strict-json",
    "envelope",
    "errors",
    "in-flight",
];

/// Every file belongs to a case with both halves, every case to a known area, and every case
/// names a contract sentence and a valid expectation.
#[test]
fn the_corpus_is_well_formed() {
    let mut halves: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for e in fs::read_dir(corpus_dir()).expect("dir") {
        let p = e.expect("entry").path();
        let stem = p.file_stem().expect("stem").to_string_lossy().into_owned();
        let slot = halves.entry(stem).or_default();
        match p.extension().and_then(|e| e.to_str()) {
            Some("bin") => slot.0 = true,
            Some("json") => slot.1 = true,
            other => panic!("stray file {p:?} ({other:?})"),
        }
    }
    let mut problems = Vec::new();
    for (stem, (bin, json)) in &halves {
        if !(*bin && *json) {
            problems.push(format!("{stem}: needs both a .bin and a .json"));
            continue;
        }
        let meta: Value = serde_json::from_slice(
            &fs::read(corpus_dir().join(format!("{stem}.json"))).expect("sidecar"),
        )
        .expect("json");
        let area = meta["area"].as_str().unwrap_or_default();
        if !(LOCAL_AREAS.contains(&area) || REPLY_AREAS.contains(&area)) {
            problems.push(format!("{stem}: unknown area {area:?}"));
        }
        if meta["contract"].as_str().is_none_or(str::is_empty) {
            problems.push(format!("{stem}: no contract sentence"));
        }
        let kind = meta["kind"].as_str().unwrap_or_default();
        if readers_of(kind).is_none() {
            problems.push(format!(
                "{stem}: kind {kind:?} is in none of SHARED_KINDS, CORE_ONLY_KINDS and HOST_ONLY_KINDS"
            ));
        }
        let shape_ok = |s: &Value| match s["expect"].as_str() {
            Some("accept") => true,
            Some("refuse") => s["code"].is_string(),
            _ => false,
        };
        if meta["expect"] == "host-disagrees" {
            problems.push(format!(
                "{stem}: host-disagrees: settle it in the host or the contract text"
            ));
        } else if !shape_ok(&meta) {
            problems.push(format!("{stem}: bad expectation"));
        }
    }
    problems.extend(map_mismatches(&halves.keys().cloned().collect()));
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Compare the case stems on disk with the stems the map lists, so a deleted or an unmapped case
/// shows as a problem. A stem is a backticked token in the last cell of a map table row.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn map_mismatches(on_disk: &BTreeSet<String>) -> Vec<String> {
    let map = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/protocol-acceptance-map.md"),
    )
    .expect("map");
    let mut mapped = BTreeSet::new();
    let mut in_cases = false;
    for line in map.lines() {
        if line.starts_with("## ") {
            in_cases =
                !line.starts_with("## Settled disagreements") && !line.starts_with("## Reading");
        }
        if !in_cases || !line.starts_with('|') {
            continue;
        }
        let cell = line.rsplit_once("| ").map_or("", |(_, last)| last);
        let cell = cell.trim_end_matches(" |").trim_end_matches('|');
        mapped.extend(cell.split('`').skip(1).step_by(2).map(str::to_owned));
    }
    let missing = on_disk
        .difference(&mapped)
        .map(|s| format!("{s}: not in the map"));
    let stale = mapped
        .difference(on_disk)
        .map(|s| format!("{s}: in the map, no case"));
    missing.chain(stale).collect()
}
