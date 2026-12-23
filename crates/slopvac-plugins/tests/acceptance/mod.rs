//! The host's side of the protocol acceptance corpus: the corpus loader, the [`Outcome`] a
//! reader reports and [`HostReader`], which reads each case through the host's public reader
//! and validators and notes the host's own text.
//!
//! It uses no `slopvac-plugin` item, so `scripts/record_protocol_host_text.sh` can build it
//! against the host of the merge base and record the snapshot of `protocol_host_text.rs`.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "test support: each test binary uses a subset of the helpers"
)]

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

use crate::common;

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
    pub fn kind(&self) -> &str {
        self.meta["kind"].as_str().expect("kind")
    }

    pub fn request(&self) -> &Value {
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
pub const SHARED_KINDS: &[&str] = &["frame", "message", "reply:error"];

/// The case kinds that only the core reads: the host's own requests, which a plugin reads. The
/// host's side of section 6 has host tests (see the map).
pub const CORE_ONLY_KINDS: &[&str] = &["requests"];

/// The case kinds whose validators stay in the host until bead `slopvac-8l4.9.216.19` moves the
/// per-hook validators, the wire types and the manifest and path checks to the core.
pub const HOST_ONLY_KINDS: &[&str] = &[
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
pub fn readers_of(kind: &str) -> Option<(bool, bool)> {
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

pub const VIOLATION: &str = "plugin-protocol-violation";
pub const OUTPUT_INVALID: &str = "plugin-output-invalid";
/// The 16 MiB default body limit, which is what a frame case reads under unless it says otherwise.
pub const DEFAULT_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub struct HostReader {
    pub replay: Option<Replay>,
    root: Option<Root>,
}

/// A running replay plugin and the file that holds its next answer.
pub struct Replay {
    plugin: Plugin,
    answer: PathBuf,
    _dir: tempfile::TempDir,
}

/// A project root with one symlink that stays inside and one that leaves it.
pub struct Root {
    root: PathBuf,
    _dir: tempfile::TempDir,
}

pub fn code_of(e: &PluginError) -> String {
    e.slopvac_code().to_owned()
}

pub fn refuse(e: &PluginError) -> Outcome {
    note(e);
    Outcome::Refuse(code_of(e))
}

thread_local! {
    /// The host's own text for the case being read: each refusal, error object and failure
    /// the host reports, in order. [`run_areas`] takes it after each host read.
    static HOST_TEXT: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Record a text the host gave for the current case.
pub fn note(text: impl std::fmt::Display) {
    HOST_TEXT.with(|t| t.borrow_mut().push(text.to_string()));
}

/// The texts recorded since the last call.
pub fn take_notes() -> Vec<String> {
    HOST_TEXT.with(|t| std::mem::take(&mut *t.borrow_mut()))
}

/// An error object as the host reads it: number, reported code, message, the plugin's own code
/// and `data`.
pub fn rpc_text(rpc: &slopvac_plugins::RpcError) -> String {
    format!(
        "{} {} {:?} {:?} {}",
        rpc.code,
        rpc.code_name(),
        rpc.message,
        rpc.plugin_code,
        rpc.data
    )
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

#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
pub fn read_frames(case: &Case) -> Outcome {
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
pub fn describe_body(body: &[u8]) -> String {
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

pub fn read_message(bytes: &[u8]) -> Outcome {
    match strict::parse(bytes)
        .map_err(|r| r.reason)
        .map(|v| check_envelope_for_fuzzing(&v))
    {
        Ok(Ok(())) => Outcome::Accept(None),
        Ok(Err(e)) | Err(e) => {
            note(e);
            Outcome::Refuse(VIOLATION.into())
        }
    }
}

pub fn read_error_object(bytes: &[u8]) -> Outcome {
    let v = match strict::parse(bytes).map_err(|r| r.reason) {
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

pub fn declaration(bytes: &[u8]) -> Outcome {
    let v = match strict::parse(bytes).map_err(|r| r.reason) {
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
pub fn document_path(case: &Case) -> Outcome {
    let req = case.request();
    let root = Path::new(req["root"].as_str().unwrap_or("/project"));
    let path = String::from_utf8(case.bytes.clone()).expect("utf-8 path");
    let given = (!req["stdin"].as_bool().unwrap_or(false)).then(|| PathBuf::from(&path));
    Outcome::Accept(Some(plugin_path(root, given.as_deref())))
}

/// A summary of per-document outcomes: `d1=ok,d2=<code>`.
pub fn summary<T>(rows: impl IntoIterator<Item = (String, Result<T, String>)>) -> Outcome {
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
pub fn ids(case: &Case, key: &str, default: &str) -> Vec<String> {
    case.request()[key].as_array().map_or_else(
        || vec![default.to_owned()],
        |a| {
            a.iter()
                .map(|v| v.as_str().expect("id").to_owned())
                .collect()
        },
    )
}

pub fn documents(case: &Case) -> Vec<Document> {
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
pub fn findings_documents(case: &Case) -> Vec<FindingsDocument> {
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
pub fn replay_spec(init: Option<&[u8]>) -> (tempfile::TempDir, PluginSpec) {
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
pub fn manifest_matching(bytes: &[u8]) -> PluginDeclaration {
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
pub fn handshake(bytes: &[u8]) -> Outcome {
    let (_dir, mut spec) = replay_spec(Some(bytes));
    spec.declaration = manifest_matching(bytes);
    match Plugin::start(&spec, &common::cfg(), &common::Allow) {
        Ok(_plugin) => Outcome::Accept(None),
        Err(e) => refuse(&e.error),
    }
}

pub fn single<T>(r: Result<T, PluginError>) -> Outcome {
    match r {
        Ok(_) => Outcome::Accept(None),
        Err(e) => refuse(&e),
    }
}

pub fn doc_outcomes<T>(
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

pub fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/protocol-acceptance")
}

/// Every case of `area`, in sidecar file-name order.
pub fn load(area: &str) -> Vec<Case> {
    load_where(|a| a == area)
}

/// Every case of the corpus, in sidecar file-name order, the order the host snapshot lists them in.
pub fn load_all() -> Vec<Case> {
    load_where(|_| true)
}

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn load_where(keep: impl Fn(&str) -> bool) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut names: Vec<_> = fs::read_dir(corpus_dir())
        .expect("corpus dir")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    names.sort();
    for path in names {
        let meta: Value = serde_json::from_slice(&fs::read(&path).expect("sidecar")).expect("json");
        if !keep(meta["area"].as_str().unwrap_or_default()) {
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
