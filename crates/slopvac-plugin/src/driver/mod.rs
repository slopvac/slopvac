//! The plugin side of the protocol: the hook trait API and the stdin and stdout driver.
//!
//! The driver runs three roles on their own threads (sdk-core-model design, section 2):
//!
//! - **The reader** is the thread that calls [`Plugin::serve`]. It owns the input, decodes
//!   each frame under the limit in force, and answers the lifecycle itself: `initialize`,
//!   `shutdown`, `$/cancelRequest`, `exit`, errors and end of input. It never waits on a
//!   handler, so a cancel or end of input behind a stuck handler is still read. It admits a
//!   hook request to the core's [`InFlight`] table without waiting: a request
//!   over `maxInFlight` is a host fault, and the plugin exits with status 1 (section 6.1).
//! - **The workers**: each admitted request runs its handler on a thread of its own. The table
//!   bounds them to `maxInFlight` pending requests plus the cancelled handlers that still run
//!   ([`MAX_CANCELLED_RUNNING`](crate::MAX_CANCELLED_RUNNING)). A panicking handler gets an
//!   `internal-error` answer and the plugin keeps running.
//! - **The writer** is the one owner of the frame stream. Reader answers take a lane of their
//!   own ahead of hook replies, so an early `request-cancelled` answer does not queue behind
//!   a large reply. The reader never waits for the writer: when the host stops reading while
//!   it keeps sending, and the reader's answers fill their lane (256 frames), the plugin exits
//!   with status 1 as for any host fault (section 6.1).
//!
//! A cancel for a running request is answered at once with `request-cancelled`, and the
//! handler's later result is dropped (section 6.2). When the table already holds
//! [`MAX_CANCELLED_RUNNING`](crate::MAX_CANCELLED_RUNNING) cancelled handlers, the cancel is
//! deferred: the request stays pending and its handler's own result answers it. Either way the
//! handler's [`Context::is_cancelled`] turns true, because cancellation is cooperative.
//!
//! End of input ends [`Plugin::serve`] at once, without waiting for a handler or the writer,
//! and [`Plugin::run`] then exits the process. `exit` waits a short while for queued answers,
//! such as the `shutdown` reply, to be written first.

mod api;
mod base64;
mod hooks;
mod outbox;
mod stdio;
mod wire;

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::frame::{FrameError, encode_frame, read_frame};
use crate::in_flight::{Cancel, InFlight, Refusal, Ticket};
use crate::limits::{
    DEFAULT_MAX_MESSAGE_BYTES, MAX_IN_FLIGHT_CEILING, MAX_REQUEST_ID, MIN_MESSAGE_BYTES,
    PRE_INIT_MAX_BODY,
};
use crate::strict::{Overflow, StrictRule, parse_wire};
use crate::typed::from_value;

pub use api::{
    BinaryBudget, BinaryDocument, BinaryError, BinaryExtractor, BinaryOutcome, BinarySegment,
    BinaryUnsupported, Completion, Context, Document, Edit, Extractor, Finding, Fixer, HookError,
    Item, Provider, Recipe, RecipeAction, RecipeFile, Rendered, Reporter, Scorer, Segment,
    SegmentKind, Tag, Tagger, Task,
};

#[cfg(unix)]
pub use stdio::take_stdout;

use hooks::{Handler, Hook, HookDecl, Kind, Outcome, Session};
use outbox::Outbox;
use wire::{ErrorObject, Range, error_frame, success_body};

/// The protocol versions this driver speaks.
const PROTOCOL: Range = Range { min: 1, max: 1 };
/// The default `maxBatchDocuments` a plugin offers.
const DEFAULT_MAX_BATCH: usize = 64;
/// How long `exit` waits for queued answers to be written. The host kills a plugin 2 s after
/// `exit` (section 3), so this stays well under that.
const EXIT_FLUSH: Duration = Duration::from_millis(500);

/// Why a [`Plugin`] could not be set up. Each variant names the value it refused.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum SetupError {
    /// The plugin name or version is empty.
    #[error("the plugin name and version must not be empty")]
    EmptyName,
    /// A hook id does not match `^[a-z][a-z0-9-]*$`.
    #[error("invalid hook id `{id}`")]
    InvalidHookId {
        /// The refused id.
        id: String,
    },
    /// The same kind and id are registered twice.
    #[error("hook {kind}/{id} registered twice")]
    DuplicateHook {
        /// The hook kind.
        kind: &'static str,
        /// The hook id.
        id: String,
    },
    /// A feature name is neither a registered form nor an `x-` name.
    #[error("invalid feature name `{name}`")]
    InvalidFeature {
        /// The refused name.
        name: String,
    },
    /// A feature is listed twice in the required or in the optional list.
    #[error("feature `{name}` listed twice")]
    DuplicateFeature {
        /// The repeated name.
        name: String,
    },
    /// A tag, suffix, harness or format of a hook declaration is invalid or repeated.
    #[error("invalid or repeated declaration value `{value}`")]
    InvalidValue {
        /// The refused value.
        value: String,
    },
    /// A binary extractor lists no formats.
    #[error("hook `{id}` lists no values")]
    NoValues {
        /// The hook id.
        id: String,
    },
    /// A limit lies outside its range: `maxInFlight` 1 to 16, `maxMessageBytes` 64 KiB or
    /// more, `maxBatchDocuments` 1 or more.
    #[error("limit {limit} out of range")]
    LimitOutOfRange {
        /// The limit's wire name.
        limit: &'static str,
    },
    /// A language binding asked for a hook kind the protocol does not define.
    #[error("unknown hook kind `{kind}`")]
    UnknownHookKind {
        /// The refused kind.
        kind: String,
    },
}

/// A plugin: its identity, its limits and its hooks. Build it, then call [`Plugin::run`].
///
/// ```no_run
/// use slopvac_plugin::{Context, Document, HookError, Plugin, Span, Tag};
///
/// fn fences(doc: &Document, _ctx: &Context) -> Result<Vec<Tag>, HookError> {
///     Ok(doc.text.match_indices("```").map(|(at, m)| {
///         Tag::new("code", Span::new(at as u64, (at + m.len()) as u64), 1.0, "fence")
///     }).collect())
/// }
///
/// # fn main() -> Result<(), slopvac_plugin::SetupError> {
/// Plugin::new("fence-tagger", "1.0.0")?.tagger("fences", &["code"], fences)?.run()
/// # }
/// ```
pub struct Plugin {
    name: String,
    version: String,
    network: bool,
    required: Vec<String>,
    optional: Vec<String>,
    max_in_flight: usize,
    max_message_bytes: u64,
    max_batch: usize,
    hooks: Vec<Hook>,
}

impl std::fmt::Debug for Plugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plugin")
            .field("name", &self.name)
            .field("version", &self.version)
            .field(
                "hooks",
                &self
                    .hooks
                    .iter()
                    .map(|h| (h.decl.kind, &h.decl.id))
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

fn slug(s: &str) -> bool {
    crate::is_kebab(s)
}

fn suffix(s: &str) -> bool {
    s.len() <= 32
        && s.strip_prefix('.').is_some_and(|rest| {
            rest.split('.').all(|p| {
                !p.is_empty()
                    && p.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
        })
}

fn values(
    id: &str,
    list: &[&str],
    required: bool,
    valid: impl Fn(&str) -> bool,
) -> Result<Vec<String>, SetupError> {
    if required && list.is_empty() {
        return Err(SetupError::NoValues { id: id.to_owned() });
    }
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for v in list {
        if !valid(v) || out.iter().any(|o| o == v) {
            return Err(SetupError::InvalidValue {
                value: (*v).to_owned(),
            });
        }
        out.push((*v).to_owned());
    }
    Ok(out)
}

impl Plugin {
    /// A plugin named `name` at `version`, with no network, no features, `maxInFlight` 1,
    /// `maxMessageBytes` 16 MiB and `maxBatchDocuments` 64.
    ///
    /// # Errors
    /// [`SetupError::EmptyName`].
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Result<Self, SetupError> {
        let (name, version) = (name.into(), version.into());
        if name.is_empty() || version.is_empty() {
            return Err(SetupError::EmptyName);
        }
        Ok(Self {
            name,
            version,
            network: false,
            required: Vec::new(),
            optional: Vec::new(),
            max_in_flight: 1,
            max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
            max_batch: DEFAULT_MAX_BATCH,
            hooks: Vec::new(),
        })
    }

    /// Declare that the plugin may open connections. It must equal the manifest's `network`.
    #[must_use]
    pub fn network(mut self, network: bool) -> Self {
        self.network = network;
        self
    }

    fn feature(mut self, name: &str, required: bool) -> Result<Self, SetupError> {
        let valid = slug(name) || name.strip_prefix("x-").is_some_and(|r| !r.is_empty());
        if !valid {
            return Err(SetupError::InvalidFeature {
                name: name.to_owned(),
            });
        }
        // Each list is checked on its own, as the host checks it (`FeatureSet`): a feature
        // may be both required and optional.
        let list = if required {
            &mut self.required
        } else {
            &mut self.optional
        };
        if list.iter().any(|f| f == name) {
            return Err(SetupError::DuplicateFeature {
                name: name.to_owned(),
            });
        }
        list.push(name.to_owned());
        Ok(self)
    }

    /// Require a feature, such as `document-path`. A host that lacks it does not load the plugin.
    ///
    /// # Errors
    /// [`SetupError::InvalidFeature`] or [`SetupError::DuplicateFeature`].
    pub fn require_feature(self, name: &str) -> Result<Self, SetupError> {
        self.feature(name, true)
    }

    /// Ask for a feature the plugin can do without. [`Context::has_feature`] says whether the
    /// host granted it.
    ///
    /// # Errors
    /// [`SetupError::InvalidFeature`] or [`SetupError::DuplicateFeature`].
    pub fn optional_feature(self, name: &str) -> Result<Self, SetupError> {
        self.feature(name, false)
    }

    /// How many hook requests may be pending at once, 1 to 16.
    ///
    /// # Errors
    /// [`SetupError::LimitOutOfRange`].
    pub fn max_in_flight(mut self, n: usize) -> Result<Self, SetupError> {
        if !(1..=MAX_IN_FLIGHT_CEILING).contains(&n) {
            return Err(SetupError::LimitOutOfRange {
                limit: "maxInFlight",
            });
        }
        self.max_in_flight = n;
        Ok(self)
    }

    /// The largest message body, 64 KiB or more. The host's lower proposal wins.
    ///
    /// # Errors
    /// [`SetupError::LimitOutOfRange`].
    pub fn max_message_bytes(mut self, n: u64) -> Result<Self, SetupError> {
        if n < MIN_MESSAGE_BYTES || usize::try_from(n).is_err() {
            return Err(SetupError::LimitOutOfRange {
                limit: "maxMessageBytes",
            });
        }
        self.max_message_bytes = n;
        Ok(self)
    }

    /// The most documents in one request, 1 or more. The host's lower proposal wins.
    ///
    /// # Errors
    /// [`SetupError::LimitOutOfRange`].
    pub fn max_batch_documents(mut self, n: usize) -> Result<Self, SetupError> {
        if n == 0 {
            return Err(SetupError::LimitOutOfRange {
                limit: "maxBatchDocuments",
            });
        }
        self.max_batch = n;
        Ok(self)
    }

    fn hook(
        mut self,
        id: &str,
        handler: Handler,
        extra: impl FnOnce(&mut HookDecl),
    ) -> Result<Self, SetupError> {
        let kind = handler.kind().as_str();
        if !slug(id) {
            return Err(SetupError::InvalidHookId { id: id.to_owned() });
        }
        if self
            .hooks
            .iter()
            .any(|h| h.decl.kind == kind && h.decl.id == id)
        {
            return Err(SetupError::DuplicateHook {
                kind,
                id: id.to_owned(),
            });
        }
        let mut decl = HookDecl {
            kind,
            id: id.to_owned(),
            formats: Vec::new(),
            tags: Vec::new(),
            suffixes: Vec::new(),
            harnesses: Vec::new(),
        };
        extra(&mut decl);
        self.hooks.push(Hook { decl, handler });
        Ok(self)
    }

    /// Register a tagger that emits the context `tags` its manifest entry lists. An empty
    /// list leaves `tags` out of the `initialize` reply, and the manifest's list binds
    /// (section 4).
    ///
    /// # Errors
    /// An invalid or repeated id or tag.
    pub fn tagger(self, id: &str, tags: &[&str], hook: impl Tagger) -> Result<Self, SetupError> {
        let tags = values(id, tags, false, slug)?;
        self.hook(id, Handler::Tagger(Box::new(hook)), |d| d.tags = tags)
    }

    /// Register an extractor for the file `suffixes` its manifest entry lists, such as `.adoc`.
    /// An empty list leaves `suffixes` out of the reply.
    ///
    /// # Errors
    /// An invalid or repeated id or suffix.
    pub fn extractor(
        self,
        id: &str,
        suffixes: &[&str],
        hook: impl Extractor,
    ) -> Result<Self, SetupError> {
        let suffixes = values(id, suffixes, false, suffix)?;
        self.hook(id, Handler::Extractor(Box::new(hook)), |d| {
            d.suffixes = suffixes;
        })
    }

    /// Register a recipe for the `harnesses` its manifest entry lists. An empty list leaves
    /// `harnesses` out of the reply.
    ///
    /// # Errors
    /// An invalid or repeated id or harness.
    pub fn recipe(
        self,
        id: &str,
        harnesses: &[&str],
        hook: impl Recipe,
    ) -> Result<Self, SetupError> {
        let harnesses = values(id, harnesses, false, slug)?;
        self.hook(id, Handler::Recipe(Box::new(hook)), |d| {
            d.harnesses = harnesses;
        })
    }

    /// Register a binary extractor for `formats`, ids from the 3.0 list of section 5.5.1.
    ///
    /// # Errors
    /// An invalid or repeated id or format.
    pub fn binary_extractor(
        self,
        id: &str,
        formats: &[&str],
        hook: impl BinaryExtractor,
    ) -> Result<Self, SetupError> {
        let formats = values(id, formats, true, |f| {
            crate::binary::BinaryFormat::from_id(f).is_some()
        })?;
        self.hook(id, Handler::BinaryExtractor(Box::new(hook)), |d| {
            d.formats = formats;
        })
    }

    /// Register a fixer.
    ///
    /// # Errors
    /// An invalid or repeated id.
    pub fn fixer(self, id: &str, hook: impl Fixer) -> Result<Self, SetupError> {
        self.hook(id, Handler::Fixer(Box::new(hook)), |_| ())
    }

    /// Register a scorer.
    ///
    /// # Errors
    /// An invalid or repeated id.
    pub fn scorer(self, id: &str, hook: impl Scorer) -> Result<Self, SetupError> {
        self.hook(id, Handler::Scorer(Box::new(hook)), |_| ())
    }

    /// Register a reporter.
    ///
    /// # Errors
    /// An invalid or repeated id.
    pub fn reporter(self, id: &str, hook: impl Reporter) -> Result<Self, SetupError> {
        self.hook(id, Handler::Reporter(Box::new(hook)), |_| ())
    }

    /// Register a provider. A plugin with a provider usually sets [`Plugin::network`].
    ///
    /// # Errors
    /// An invalid or repeated id.
    pub fn provider(self, id: &str, hook: impl Provider) -> Result<Self, SetupError> {
        self.hook(id, Handler::Provider(Box::new(hook)), |_| ())
    }

    /// Serve on the process's standard streams, then exit with the protocol's status.
    ///
    /// Standard output carries frames only. The driver keeps a close-on-exec duplicate of
    /// descriptor 1 for frames and points descriptor 1 at standard error, so `println!`, a
    /// library that writes to stdout and a child process that inherits it all reach standard
    /// error. On a target without `dup2` (native Windows, out of scope for 3.0) descriptor 1
    /// stays as it is, and a handler must not write to it.
    ///
    /// The process exits with `std::process::exit`, without waiting for running handlers: 0
    /// after `shutdown` and then `exit` or end of input, 1 otherwise.
    pub fn run(self) -> ! {
        let code = match stdio::take_stdout() {
            Ok(frames) => self.serve(std::io::stdin().lock(), frames),
            Err(_) => 1,
        };
        std::process::exit(code)
    }

    /// Serve on `input` and `output` and return the exit status, for tests and for bindings
    /// that own the descriptors. The calling thread is the reader. It returns at `exit`, at
    /// end of input, at a framing error and at a host fault, without joining the handler
    /// threads, which keep running detached until they return.
    pub fn serve<R: BufRead, W: Write + Send + 'static>(self, mut input: R, output: W) -> i32 {
        let Ok(outbox) = Outbox::start(output) else {
            return 1;
        };
        let mut reader = Reader {
            plugin: Arc::new(Served {
                hooks: self.hooks,
                table: Mutex::new(Table {
                    in_flight: InFlight::new(self.max_in_flight),
                    tokens: HashMap::new(),
                }),
            }),
            identity: Identity {
                name: self.name,
                version: self.version,
                network: self.network,
                required: self.required,
                optional: self.optional,
                max_in_flight: self.max_in_flight,
                max_message_bytes: self.max_message_bytes,
                max_batch: self.max_batch,
            },
            outbox,
            state: State::New,
            limit: PRE_INIT_MAX_BODY,
            session: None,
        };
        loop {
            let body = match read_frame(&mut input, reader.limit) {
                Ok(Some(body)) => body,
                Ok(None) | Err(FrameError::Io(_)) => return reader.end(None),
                Err(FrameError::Framing(_)) => return reader.end(Some(1)),
            };
            if let Some(code) = reader.message(&body) {
                return code;
            }
            // Section 6.1: a host that sends more than the plugin can answer without reading
            // the answers is a host fault.
            if reader.outbox.overflowed() {
                return reader.end(Some(1));
            }
        }
    }
}

/// What the reader knows of the plugin for `initialize`.
struct Identity {
    name: String,
    version: String,
    network: bool,
    required: Vec<String>,
    optional: Vec<String>,
    max_in_flight: usize,
    max_message_bytes: u64,
    max_batch: usize,
}

/// What the reader and the workers share.
struct Served {
    hooks: Vec<Hook>,
    table: Mutex<Table>,
}

impl Served {
    fn lock(&self) -> MutexGuard<'_, Table> {
        // The table's methods do not panic, so a poisoned lock still holds a consistent table.
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The core's in-flight table, and the cancel flag of each running handler.
struct Table {
    in_flight: InFlight,
    tokens: HashMap<u64, Arc<AtomicBool>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    New,
    Ready,
    ShutDown,
}

struct Reader {
    plugin: Arc<Served>,
    identity: Identity,
    outbox: Arc<Outbox>,
    state: State,
    limit: usize,
    session: Option<Arc<Session>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitParams {
    protocol_version: u64,
    #[serde(default = "one")]
    min_protocol_version: u64,
    capabilities: InitCapabilities,
    limits: InitLimits,
    offline: bool,
}

fn one() -> u64 {
    1
}

#[derive(Deserialize)]
struct InitCapabilities {
    features: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitLimits {
    max_message_bytes: u64,
    max_batch_documents: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InitResult<'a> {
    protocol_version: u64,
    plugin_info: NameVersion<'a>,
    capabilities: Capabilities<'a>,
    limits: ReplyLimits,
}

#[derive(Serialize)]
struct NameVersion<'a> {
    name: &'a str,
    version: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Capabilities<'a> {
    hooks: Vec<&'a HookDecl>,
    features: Features<'a>,
    requires_network: bool,
}

#[derive(Serialize)]
struct Features<'a> {
    required: &'a [String],
    optional: &'a [String],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_field_names,
    reason = "the field names are the wire names of the limits"
)]
struct ReplyLimits {
    max_message_bytes: u64,
    max_batch_documents: u64,
    max_in_flight: usize,
}

impl Reader {
    /// End of input (`None`) or a fatal status: stop at once. The peer is gone or broke the
    /// protocol, so nothing waits for the writer or a handler.
    fn end(&self, fatal: Option<i32>) -> i32 {
        self.outbox.abandon();
        fatal.unwrap_or(self.status())
    }

    /// The exit status of a clean end: 0 after `shutdown`, 1 otherwise (section 3).
    fn status(&self) -> i32 {
        i32::from(self.state != State::ShutDown)
    }

    fn reply_error(&self, id: Option<u64>, error: &ErrorObject) {
        self.outbox.control(error_frame(id, error));
    }

    fn reply<T: Serialize>(&self, id: u64, result: &T) {
        match success_body(id, result) {
            Ok(body) => self.outbox.control(encode_frame(&body)),
            Err(_) => self.reply_error(Some(id), &ErrorObject::internal(wire::OUTPUT_INVALID)),
        }
    }

    /// Handle one body. `Some(status)` ends the session.
    fn message(&mut self, body: &[u8]) -> Option<i32> {
        let (value, overflow) = match parse_wire(body) {
            Ok(parsed) => parsed,
            Err(e) => {
                return match e.rule() {
                    // Section 2.2: a duplicate key or a deeper value is a framing error.
                    Some(StrictRule::DuplicateKey { .. } | StrictRule::Nesting { .. }) => {
                        Some(self.end(Some(1)))
                    }
                    // An integer outside ±(2^53-1) makes the message invalid (section 2.2).
                    Some(_) => {
                        self.reply_error(None, &ErrorObject::invalid_request(wire::NOT_A_MESSAGE));
                        None
                    }
                    None => {
                        self.reply_error(None, &ErrorObject::parse());
                        None
                    }
                };
            }
        };
        let Value::Object(msg) = &value else {
            // A top-level array (a JSON-RPC batch) or a scalar (section 2.1).
            self.reply_error(None, &ErrorObject::invalid_request(wire::NOT_A_MESSAGE));
            return None;
        };
        let id = match msg.get("id") {
            None => None,
            Some(v) => {
                let Some(n) = v.as_u64().filter(|n| (1..=MAX_REQUEST_ID).contains(n)) else {
                    self.reply_error(None, &ErrorObject::invalid_request(wire::BAD_ID));
                    return None;
                };
                Some(n)
            }
        };
        if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            self.reply_error(id, &ErrorObject::invalid_request(wire::NOT_A_MESSAGE));
            return None;
        }
        let Some(method) = msg
            .get("method")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
        else {
            // A response from the host: v1 plugins send no requests, so it answers nothing.
            if !msg.contains_key("result") && !msg.contains_key("error") {
                self.reply_error(id, &ErrorObject::invalid_request(wire::NOT_A_MESSAGE));
            }
            return None;
        };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match id {
            None => self.notification(method, &params),
            Some(id) => self.request(id, method, params, &overflow.under("/params")),
        }
    }

    fn notification(&mut self, method: &str, params: &Value) -> Option<i32> {
        match method {
            "exit" => {
                self.outbox.flush_and_close(EXIT_FLUSH);
                Some(self.status())
            }
            "$/cancelRequest" => {
                if let Some(id) = params.get("id").and_then(Value::as_u64) {
                    self.cancel(id);
                }
                None
            }
            _ => None,
        }
    }

    fn cancel(&self, id: u64) {
        let mut table = self.plugin.lock();
        let cancel = table.in_flight.cancel(id);
        if !matches!(cancel, Cancel::Unknown)
            && let Some(token) = table.tokens.get(&id)
        {
            token.store(true, Ordering::Release);
        }
        drop(table);
        // Deferred: the request keeps its place and the handler's result answers it. Unknown:
        // the request is not pending, and the cancel is ignored (section 6.2).
        if let Cancel::Answered(response) = cancel
            && let Ok(body) = serde_json::to_vec(&response)
        {
            self.outbox.control(encode_frame(&body));
        }
    }

    fn request(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
        overflow: &Overflow,
    ) -> Option<i32> {
        if method == "initialize" {
            match self.state {
                State::New => self.initialize(id, &params),
                State::Ready => self.reply_error(
                    Some(id),
                    &ErrorObject::invalid_request(wire::ALREADY_INITIALIZED),
                ),
                State::ShutDown => {
                    self.reply_error(Some(id), &ErrorObject::invalid_request(wire::SHUT_DOWN));
                }
            }
            return None;
        }
        match self.state {
            State::New => {
                self.reply_error(Some(id), &ErrorObject::not_initialized());
                return None;
            }
            State::ShutDown => {
                self.reply_error(Some(id), &ErrorObject::invalid_request(wire::SHUT_DOWN));
                return None;
            }
            State::Ready => {}
        }
        if method == "shutdown" {
            self.state = State::ShutDown;
            self.reply(id, &());
            return None;
        }
        let Some(kind) = Kind::of_method(method)
            .filter(|k| self.plugin.hooks.iter().any(|h| h.handler.kind() == *k))
        else {
            self.reply_error(Some(id), &ErrorObject::method_not_found());
            return None;
        };
        if hooks::reads_overflow(kind, &params, overflow) {
            // A number that no finite f64 holds, in a field the hook's reader reads.
            self.reply_error(Some(id), &ErrorObject::invalid_params(wire::BAD_PARAMS));
            return None;
        }
        self.admit(id, kind, params)
    }

    fn initialize(&mut self, id: u64, params: &Value) {
        let Ok(p) = from_value::<InitParams>(params) else {
            self.reply_error(Some(id), &ErrorObject::invalid_params(wire::BAD_PARAMS));
            return;
        };
        let limits_ok =
            p.limits.max_message_bytes >= MIN_MESSAGE_BYTES && p.limits.max_batch_documents >= 1;
        if p.protocol_version < 1 || p.min_protocol_version < 1 || !limits_ok {
            self.reply_error(Some(id), &ErrorObject::invalid_params(wire::BAD_PARAMS));
            return;
        }
        if p.protocol_version < PROTOCOL.min || p.min_protocol_version > PROTOCOL.max {
            self.reply_error(Some(id), &ErrorObject::version(PROTOCOL));
            return;
        }
        let offered: Vec<&str> = p
            .capabilities
            .features
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let me = &self.identity;
        if let Some(missing) = me.required.iter().find(|f| !offered.contains(&f.as_str())) {
            self.reply_error(Some(id), &ErrorObject::feature(missing));
            return;
        }
        let granted: Arc<[String]> = me
            .required
            .iter()
            .chain(&me.optional)
            .filter(|f| offered.contains(&f.as_str()))
            .cloned()
            .collect();
        let max_message_bytes = p.limits.max_message_bytes.min(me.max_message_bytes);
        let max_batch = usize::try_from(p.limits.max_batch_documents)
            .map_or(me.max_batch, |n| n.min(me.max_batch));
        // The plugin's own limit fits a usize (`Plugin::max_message_bytes`), and this is at most it.
        let Ok(max_body) = usize::try_from(max_message_bytes) else {
            self.reply_error(Some(id), &ErrorObject::invalid_params(wire::BAD_PARAMS));
            return;
        };
        let result = InitResult {
            protocol_version: p.protocol_version.min(PROTOCOL.max),
            plugin_info: NameVersion {
                name: &me.name,
                version: &me.version,
            },
            capabilities: Capabilities {
                hooks: self.plugin.hooks.iter().map(|h| &h.decl).collect(),
                features: Features {
                    required: &me.required,
                    optional: &me.optional,
                },
                requires_network: me.network,
            },
            limits: ReplyLimits {
                max_message_bytes,
                max_batch_documents: max_batch as u64,
                max_in_flight: me.max_in_flight,
            },
        };
        self.reply(id, &result);
        // The negotiated limit binds the next frame, which this thread reads after this
        // returns (section 2.2).
        self.limit = max_body;
        self.session = Some(Arc::new(Session {
            offline: p.offline,
            features: granted,
            max_batch,
            max_body,
        }));
        self.state = State::Ready;
    }

    fn admit(&self, id: u64, kind: Kind, params: Value) -> Option<i32> {
        let Some(session) = self.session.clone() else {
            self.reply_error(Some(id), &ErrorObject::not_initialized());
            return None;
        };
        let token = Arc::new(AtomicBool::new(false));
        let mut table = self.plugin.lock();
        let ticket = match table.in_flight.admit(id) {
            Ok(ticket) => ticket,
            Err(Refusal::IdPending { .. }) => {
                drop(table);
                self.reply_error(Some(id), &ErrorObject::invalid_request(wire::ID_PENDING));
                return None;
            }
            // Section 6.1: a request over maxInFlight is a host fault, as a framing error is.
            Err(_) => {
                drop(table);
                return Some(self.end(Some(1)));
            }
        };
        table.tokens.insert(id, Arc::clone(&token));
        drop(table);
        let ctx = Context::new(
            id,
            session.offline,
            Arc::clone(&session.features),
            Arc::clone(&token),
        );
        let outbox = Arc::clone(&self.outbox);
        let job = Arc::new(Job {
            plugin: Arc::clone(&self.plugin),
            token,
            ticket: Mutex::new(Some(ticket)),
        });
        let worker = Arc::clone(&job);
        let spawned = std::thread::Builder::new()
            .name("slopvac-hook".to_owned())
            .spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    hooks::run(&worker.plugin.hooks, kind, id, &params, &session, &ctx)
                }));
                let frame = match outcome {
                    Ok(Outcome::Body(body)) => encode_frame(&body),
                    Ok(Outcome::Error(error)) => error_frame(Some(id), &error),
                    Ok(Outcome::Cancelled) => error_frame(Some(id), &ErrorObject::cancelled()),
                    Err(_) => error_frame(Some(id), &hooks::hook_failed()),
                };
                // Reserve the writer's place before the ticket goes back, so the request stays
                // pending, and counts toward maxInFlight, while the writer is behind.
                let place = outbox.reserve();
                if worker.finish() {
                    place.send(frame);
                }
            });
        if spawned.is_err() && job.finish() {
            self.reply_error(Some(id), &hooks::hook_failed());
        }
        None
    }
}

/// A running handler's claim on the table: its cancel flag and its ticket.
struct Job {
    plugin: Arc<Served>,
    token: Arc<AtomicBool>,
    ticket: Mutex<Option<Ticket>>,
}

impl Job {
    /// Give the ticket back, once. Returns whether the result answers the request.
    fn finish(&self) -> bool {
        let Some(ticket) = self
            .ticket
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return false;
        };
        let id = ticket.id();
        let mut table = self.plugin.lock();
        if table
            .tokens
            .get(&id)
            .is_some_and(|t| Arc::ptr_eq(t, &self.token))
        {
            table.tokens.remove(&id);
        }
        table.in_flight.finish(ticket)
    }
}
