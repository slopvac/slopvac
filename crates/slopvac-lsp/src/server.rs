//! The server: initialize, the message loop and the handlers.
//!
//! Threads: the caller's thread reads messages and answers requests. One worker thread
//! lints. A change notification stores the new text and queues the document on a
//! `crossbeam-channel`; the worker takes everything queued, lints each document once at its
//! latest version and publishes diagnostics. There is no async runtime.
//!
//! The server asks for full document sync, so a buffer is always the exact text the client
//! holds. Positions are derived from that text with the negotiated encoding every time they
//! are needed and are never stored across versions (`docs/contract/positions.md`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, CodeActionParams,
    CodeActionProviderCapability, Diagnostic, DiagnosticSeverity, DidChangeTextDocumentParams,
    DidChangeWatchedFilesParams, DidChangeWatchedFilesRegistrationOptions,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams, FileEvent,
    FileSystemWatcher, GlobPattern, Hover, HoverContents, HoverParams, HoverProviderCapability,
    InitializeParams, InitializeResult, MarkupContent, MarkupKind, MessageType, NumberOrString,
    Position, PositionEncodingKind, PublishDiagnosticsParams, Range, Registration,
    RegistrationParams, SaveOptions, ServerCapabilities, ServerInfo, ShowMessageParams,
    TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions,
    TextDocumentSyncSaveOptions, TextEdit, Unregistration, UnregistrationParams, Uri,
    WorkspaceEdit,
};
use slopvac_engine::checked_allow_directive;
use slopvac_model::{Notice, PositionEncoding, Severity, SourceIndex};

use slopvac_messages::{Catalog, render};

use crate::analysis::{Analysis, Item, analyze, unreadable_path};
use crate::convert::{item_range, span_range, touches};
use crate::linter::{Check, ConfigFailure, Linter};
use crate::messages::{LspMessage, ServerError};
use crate::uri::{file_path, file_uri};

/// How long a clean exit waits for queued diagnostics to reach the client.
const FLUSH_WAIT: Duration = Duration::from_secs(5);

/// How long the end of a session waits for the lint worker to finish what is queued.
const WORKER_WAIT: Duration = Duration::from_secs(5);

/// How a served session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The client sent `shutdown`, then `exit`. The process exits with status 0.
    AfterShutdown,
    /// The client sent `exit` with no `shutdown`, or went away. The process exits with
    /// status 1, as the protocol says.
    WithoutShutdown,
}

/// The language server.
pub struct Server {
    linter: Arc<dyn Linter>,
    checks: Vec<Arc<dyn Check>>,
    hook: Option<PublishHook>,
    startup: Vec<Notice>,
    startup_failures: Vec<ConfigFailure>,
}

/// Called with the document uri while the document lock is held, after a diagnostics
/// message was found fresh and before it is queued.
type PublishHook = Arc<dyn Fn(&str) + Send + Sync>;

impl Server {
    /// A server that lints with `linter`.
    #[must_use]
    pub fn new(linter: Arc<dyn Linter>) -> Self {
        Self {
            linter,
            checks: Vec::new(),
            hook: None,
            startup: Vec::new(),
            startup_failures: Vec::new(),
        }
    }

    /// Show `failure` right after the handshake, the way a reload that fails shows it: on the
    /// file that failed, until a later reload no longer finds it. It is a failure of a config
    /// the linter read at startup. Each call adds one failure.
    #[must_use]
    pub fn with_startup_failure(mut self, failure: ConfigFailure) -> Self {
        self.startup_failures.push(failure);
        self
    }

    /// Show `notices` to the client once, as `window/showMessage` warnings, right after the
    /// handshake. They are the facts about the config the linter was built from, such as
    /// a rule id that no rule has. Linting goes on.
    #[must_use]
    pub fn with_startup_notices(mut self, notices: Vec<Notice>) -> Self {
        self.startup = notices;
        self
    }

    /// Run `hook` with the document uri between the freshness check and queueing a
    /// diagnostics message, with the document lock held. Tests use it to interleave a close
    /// at the worst moment.
    #[doc(hidden)]
    #[must_use]
    pub fn with_pre_publish_hook(mut self, hook: PublishHook) -> Self {
        self.hook = Some(hook);
        self
    }

    /// Run an extra [`Check`] on every buffer, such as the terms check or front-matter
    /// validation.
    #[must_use]
    pub fn with_check(mut self, check: Arc<dyn Check>) -> Self {
        self.checks.push(check);
        self
    }

    /// Serve one client until it sends `shutdown` and `exit`.
    pub fn serve(self, connection: &Connection) -> Result<Exit, ServerError> {
        let (id, params) = connection
            .initialize_start()
            .map_err(ServerError::protocol)?;
        let params: InitializeParams =
            serde_json::from_value(params).map_err(|e| ServerError::initialize(&e))?;
        let encoding = negotiate(&params);
        let can_watch = params
            .capabilities
            .workspace
            .as_ref()
            .and_then(|w| w.did_change_watched_files.as_ref())
            .and_then(|w| w.dynamic_registration)
            .unwrap_or(false);
        // The result holds only strings, booleans and numbers, so this does not fail. If it
        // ever does, the cause is server-built and stays attached.
        let init = ServerError::initialize_value(&InitializeResult {
            capabilities: capabilities(encoding),
            server_info: Some(ServerInfo {
                name: "slopvac".to_owned(),
                version: None,
            }),
        })?;
        connection
            .initialize_finish(id, init)
            .map_err(ServerError::protocol)?;

        let shared = Arc::new(Shared {
            linter: self.linter,
            checks: self.checks,
            encoding,
            docs: Mutex::new(HashMap::new()),
            next_generation: AtomicU64::new(1),
            hook: self.hook,
            config_shown: Mutex::new(ConfigShown::default()),
            epoch: AtomicU64::new(0),
            can_watch,
            watch: Mutex::new(Watch::default()),
        });
        // Diagnostics are queued here under the document lock, in the order the lock
        // decided, and a writer thread sends them. The transport may block when the client
        // reads slowly, and that must never hold up the document lock.
        let (queue_tx, queue_rx) = crossbeam_channel::unbounded::<Message>();
        let transport = connection.sender.clone();
        let (flushed_tx, flushed) = crossbeam_channel::bounded::<()>(1);
        // Never joined: a client that stopped reading blocks it for good.
        std::thread::Builder::new()
            .name("slopvac-lsp-write".to_owned())
            .spawn(move || {
                for message in queue_rx {
                    if transport.send(message).is_err() {
                        break;
                    }
                }
                let _ = flushed_tx.send(());
            })
            .map_err(|_| ServerError::WorkerPanicked)?;
        let (jobs_tx, jobs_rx) = crossbeam_channel::unbounded::<String>();
        let (worker_done_tx, worker_done) = crossbeam_channel::bounded::<()>(1);
        // Joined only when it ends within `WORKER_WAIT`: a lint that does not end keeps it
        // running until the process exits.
        let worker = {
            let shared = Arc::clone(&shared);
            let out = queue_tx.clone();
            std::thread::Builder::new()
                .name("slopvac-lsp-lint".to_owned())
                .spawn(move || {
                    worker(&shared, &jobs_rx, &out);
                    // The send fails only when `serve` stopped waiting, so no one needs it.
                    let _ = worker_done_tx.send(());
                })
                .map_err(|_| ServerError::WorkerPanicked)?
        };
        // `initialize_finish` has taken the client's `initialized`, so the client is ready.
        for notice in &self.startup {
            show_warning(&queue_tx, notice);
        }
        show_config_failures(
            &shared,
            &self.startup_failures,
            &[],
            Shown::Replace(None),
            &queue_tx,
        );
        sync_watch(&shared, &queue_tx);
        let result = main_loop(&shared, connection, &jobs_tx, &queue_tx);
        drop(jobs_tx);
        // A worker that panicked drops its sender without sending, so the wait ends at once
        // and the join reports the panic.
        if !matches!(
            worker_done.recv_timeout(WORKER_WAIT),
            Err(crossbeam_channel::RecvTimeoutError::Timeout)
        ) {
            worker.join().map_err(|_| ServerError::WorkerPanicked)?;
        }
        drop(queue_tx);
        if result.is_ok() {
            // Give the writer time to flush what is queued. A client that stopped reading
            // after `shutdown` must not keep the process alive, so the wait is bounded and
            // the writer is left to end with the process. After an error the transport may
            // be stuck, so nothing waits for it.
            let _ = flushed.recv_timeout(FLUSH_WAIT);
        }
        result
    }
}

fn negotiate(params: &InitializeParams) -> PositionEncoding {
    let offered: Option<Vec<&str>> = params
        .capabilities
        .general
        .as_ref()
        .and_then(|g| g.position_encodings.as_ref())
        .map(|kinds| kinds.iter().map(PositionEncodingKind::as_str).collect());
    PositionEncoding::negotiate(offered.as_deref())
}

fn capabilities(encoding: PositionEncoding) -> ServerCapabilities {
    ServerCapabilities {
        position_encoding: Some(PositionEncodingKind::new(encoding.name())),
        text_document_sync: Some(TextDocumentSyncCapability::Options(
            TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::FULL),
                save: Some(TextDocumentSyncSaveOptions::SaveOptions(SaveOptions {
                    include_text: Some(false),
                })),
                ..TextDocumentSyncOptions::default()
            },
        )),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
        ..ServerCapabilities::default()
    }
}

struct Doc {
    /// Identifies this text of this open document. Every open, change and save takes a new
    /// one, so a close and reopen at the same client version is told apart from the old
    /// document. Results are cached and published only for the generation they linted.
    generation: u64,
    version: i32,
    text: Arc<str>,
    analysis: Option<Arc<Analysis>>,
}

struct Shared {
    linter: Arc<dyn Linter>,
    checks: Vec<Arc<dyn Check>>,
    encoding: PositionEncoding,
    /// Held while a diagnostics message is sent, so a document cannot close between the
    /// freshness check and the publish.
    docs: Mutex<HashMap<String, Doc>>,
    next_generation: AtomicU64,
    hook: Option<PublishHook>,
    /// The config failures shown, and the reload that replaces them.
    config_shown: Mutex<ConfigShown>,
    /// Counts config reloads. It is odd while a reload runs and even otherwise. An analysis
    /// is kept and published only when the epoch it began under is even and still current,
    /// so a lint never straddles a reload: one that began before the reload, or while it
    /// ran, carries a result of the old config, and the reload lints the document again.
    epoch: AtomicU64,
    /// Whether the client can register file watchers.
    can_watch: bool,
    /// The watcher registration the client holds. Held while the linter is told what a
    /// registration covers, so that news follows the order of the registrations.
    watch: Mutex<Watch>,
}

/// The config failures shown, and how a failure that the worker drained joins them. A
/// failure carries the load of the linter it was drained under (see [`crate::Reloaded::load`]), so
/// whatever the worker and a reload interleave, one taken before a reload began is dropped and
/// one taken after is shown: no lock is held across a call to the linter.
#[derive(Default)]
struct ConfigShown {
    /// The uris that carry a config failure diagnostic, while one is shown, with it.
    uris: BTreeMap<String, Diagnostic>,
    /// The load of the last reload that replaced the failures shown, once one did.
    applied: Option<u64>,
    /// Whether a reload runs whose failures are not shown yet.
    reloading: bool,
    /// Failures drained while a reload ran, and the files a read cleared meanwhile, with the
    /// load each was drained under, in the order drained. The reload shows those of its own
    /// load beside its own failures, and drops the rest as stale.
    held: Vec<(u64, Held)>,
}

/// What a drain found while a reload ran.
enum Held {
    /// A config failure.
    Failure(ConfigFailure),
    /// A config file read without a failure since one showed on it.
    Cleared(PathBuf),
}

/// The file watchers registered with the client.
#[derive(Default)]
struct Watch {
    /// Counts registrations. It numbers the next registration id.
    registrations: u64,
    /// The globs of the current registration, once there is one.
    globs: Option<Vec<String>>,
    /// The files the current registration watches, as the linter named them.
    files: Vec<PathBuf>,
}

impl Shared {
    fn docs(&self) -> std::sync::MutexGuard<'_, HashMap<String, Doc>> {
        self.docs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, uri: &str, version: i32, text: String) {
        self.docs().insert(
            uri.to_owned(),
            Doc {
                generation: self.next_generation.fetch_add(1, Ordering::Relaxed),
                version,
                text: text.into(),
                analysis: None,
            },
        );
    }

    /// Drop the cached result of `uri` and start a new generation, so a lint that is still
    /// running for the old one is discarded.
    fn invalidate(&self, uri: &str) {
        if let Some(doc) = self.docs().get_mut(uri) {
            doc.generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
            doc.analysis = None;
        }
    }

    /// The current epoch (see [`Shared::epoch`]).
    fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// Whether work that began under `epoch` still belongs to the config on disk: no reload
    /// ran or began since, and none was running when it began.
    fn settled(&self, epoch: u64) -> bool {
        epoch.is_multiple_of(2) && self.epoch() == epoch
    }

    /// The paths of the documents open now. A path that is not text is left out, as such a
    /// document is not linted.
    fn open_paths(&self) -> Vec<String> {
        self.docs()
            .keys()
            .filter_map(|uri| document_path(uri))
            .collect()
    }

    /// Mark a reload as running. Under the document lock, so a publication either happened
    /// before this or sees the new epoch.
    fn begin_reload(&self) {
        let _docs = self.docs();
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Mark the reload as done, and drop every cached result and start a new generation for
    /// each open document, in one step under the document lock. Returns their uris, to be
    /// queued for linting.
    fn end_reload(&self) -> Vec<String> {
        let mut docs = self.docs();
        let uris = docs
            .iter_mut()
            .map(|(uri, doc)| {
                doc.generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
                doc.analysis = None;
                uri.clone()
            })
            .collect();
        self.epoch.fetch_add(1, Ordering::SeqCst);
        uris
    }

    /// Whether `uri` is a config file: a `slopvac.toml`, or a file the linter read.
    fn is_config(&self, uri: &str) -> bool {
        let Some(path) = file_path(uri) else {
            return false;
        };
        path.file_name() == Some(OsStr::new(CONFIG_NAME)) || self.linter.watches(&path)
    }

    /// The analysis of the current version of `uri`, linting if none is cached. The lock is
    /// not held while linting.
    fn analysis(&self, uri: &str) -> Option<(Arc<str>, Arc<Analysis>)> {
        let (generation, version, text, epoch) = {
            let docs = self.docs();
            let doc = docs.get(uri)?;
            if let Some(done) = &doc.analysis {
                return Some((Arc::clone(&doc.text), Arc::clone(done)));
            }
            (
                doc.generation,
                doc.version,
                Arc::clone(&doc.text),
                self.epoch(),
            )
        };
        // A path that is not text cannot go to the linter, which takes it as text, and a
        // lossy copy would lint a different file.
        let done = Arc::new(match document_path(uri) {
            Some(path) => analyze(
                self.linter.as_ref(),
                &self.checks,
                &path,
                generation,
                epoch,
                version,
                &text,
            ),
            None => unreadable_path(generation, epoch, version),
        });
        if let Some(doc) = self.docs().get_mut(uri)
            && doc.generation == generation
            && self.settled(epoch)
        {
            doc.analysis = Some(Arc::clone(&done));
        }
        Some((text, done))
    }

    fn diagnostics(&self, text: &str, analysis: &Analysis) -> Vec<Diagnostic> {
        let index = SourceIndex::buffer(text);
        analysis
            .items
            .iter()
            .filter_map(|item| Some(diagnostic(item, item_range(&index, item, self.encoding)?)))
            .collect()
    }
}

/// The method the config watchers are registered for.
const WATCH_METHOD: &str = "workspace/didChangeWatchedFiles";

/// The file name of the project config.
const CONFIG_NAME: &str = "slopvac.toml";

/// Ask the client to tell us when a config file changes on disk: any `slopvac.toml`, and
/// each file the linter read or tried to read, which can sit outside the project through
/// `extends`. The list changes with the config and with the nested configs that linting
/// finds, so the registration is replaced whenever the list differs from the one the client
/// holds.
fn sync_watch(shared: &Shared, out: &Sender<Message>) {
    if !shared.can_watch {
        return;
    }
    let files = shared.linter.watched();
    let globs: Vec<String> = std::iter::once(format!("**/{CONFIG_NAME}"))
        .chain(files.iter().map(|path| literal_glob(path)))
        .collect();
    let mut watch = shared.watch.lock().unwrap_or_else(PoisonError::into_inner);
    if watch.globs.as_ref() == Some(&globs) {
        return;
    }
    let watchers = globs
        .iter()
        .map(|glob| FileSystemWatcher {
            glob_pattern: GlobPattern::String(glob.clone()),
            kind: None,
        })
        .collect();
    // Strings only, so the conversion does not fail. Were it to, the client keeps the
    // registration it holds, rather than one that watches nothing.
    let Ok(register_options) =
        serde_json::to_value(DidChangeWatchedFilesRegistrationOptions { watchers })
    else {
        return;
    };
    // The client may remove the old registration before it takes the new one, so the old one
    // covers nothing from here on, and the new one only once the client acknowledges it
    // ([`answered`]). The new registration still goes first, for a client that takes requests
    // in order.
    let replaced = watch.globs.take().map(|_| watch.registrations);
    if replaced.is_some() {
        shared.linter.uncover();
    }
    watch.registrations += 1;
    let request = Request::new(
        RequestId::from(watch_id(watch.registrations)),
        "client/registerCapability".to_owned(),
        RegistrationParams {
            registrations: vec![Registration {
                id: watch_id(watch.registrations),
                method: WATCH_METHOD.to_owned(),
                register_options: Some(register_options),
            }],
        },
    );
    let _ = out.send(Message::Request(request));
    if let Some(old) = replaced {
        let request = Request::new(
            RequestId::from(format!("slopvac-unwatch-config-{old}")),
            "client/unregisterCapability".to_owned(),
            UnregistrationParams {
                unregisterations: vec![Unregistration {
                    id: watch_id(old),
                    method: WATCH_METHOD.to_owned(),
                }],
            },
        );
        let _ = out.send(Message::Request(request));
    }
    watch.globs = Some(globs);
    watch.files = files;
}

/// Handle the client's answer `response` to a request of the server. The answer to the watch
/// registration the client holds starts the check of what changed before it
/// ([`reconcile`]). A client that refused the registration watches nothing, and the check
/// still finds what changed meanwhile.
fn answered(shared: &Shared, response: &Response, jobs: &Sender<String>, out: &Sender<Message>) {
    let changed = reconcile(shared, &response.id, response.response_result.is_ok());
    if !changed.is_empty() {
        reload(shared, &changed, jobs, out);
    }
}

/// The files that changed before the client's watch covered them, when `id` is the
/// registration the client holds now: a registration is coverage only once the client
/// acknowledged it, and a change before that sends no event. The linter learns which files
/// that registration watches, none when the client refused it (`taken` is false), and
/// compares what each cached build read with the disk ([`Linter::reconcile`]).
///
/// The watch lock is held throughout, so the coverage belongs to the registration it was
/// checked for: a replacement waits, and takes the coverage after it ([`sync_watch`]).
fn reconcile(shared: &Shared, id: &RequestId, taken: bool) -> Vec<PathBuf> {
    let watch = shared.watch.lock().unwrap_or_else(PoisonError::into_inner);
    if watch.globs.is_none() || *id != RequestId::from(watch_id(watch.registrations)) {
        return Vec::new();
    }
    let covered = if taken { &watch.files[..] } else { &[] };
    shared.linter.reconcile(covered)
}

/// `path` as a glob that matches that path only. The glob syntax of the protocol reads `*`,
/// `?`, `{`, `}`, `[` and a `]` that no class holds, and has no escape, so each is written as a
/// one-character class. A `]` comes first in its class (`[]]`), where it is a member.
///
/// The protocol carries text, so a byte run that is not UTF-8 is written as `*`. That glob
/// matches the path and perhaps others; [`Linter::watches`] decides on the exact path.
fn literal_glob(path: &Path) -> String {
    let mut glob = String::new();
    for chunk in path.as_os_str().as_encoded_bytes().utf8_chunks() {
        for c in chunk.valid().chars() {
            if matches!(c, '*' | '?' | '{' | '}' | '[' | ']') {
                glob.push('[');
                glob.push(c);
                glob.push(']');
            } else {
                glob.push(c);
            }
        }
        // A literal `*` is written `[*]`, so a trailing `*` here comes from an earlier run.
        if !chunk.invalid().is_empty() && !glob.ends_with('*') {
            glob.push('*');
        }
    }
    glob
}

fn watch_id(n: u64) -> String {
    format!("slopvac-watch-config-{n}")
}

/// Read the config again after the files `changed` changed, show what that found, and lint
/// every open document again.
fn reload(shared: &Shared, changed: &[PathBuf], jobs: &Sender<String>, out: &Sender<Message>) {
    // Before the linter begins its new load, so a failure drained under that load is held for
    // this reload to show.
    shared
        .config_shown
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .reloading = true;
    shared.begin_reload();
    let open = shared.open_paths();
    let reloaded = shared.linter.reload(changed, &open);
    // Every open document starts over before anything of the reload is shown.
    let open = shared.end_reload();
    for notice in &reloaded.notices {
        show_warning(out, notice);
    }
    show_config_failures(
        shared,
        &reloaded.failures,
        &[],
        Shown::Replace(Some(reloaded.load)),
        out,
    );
    sync_watch(shared, out);
    for uri in open {
        let _ = jobs.send(uri);
    }
}

/// The path to lint the document at `uri` under: the path of a local file, else the uri as
/// the client wrote it. `None` when a local file's path is not UTF-8.
fn document_path(uri: &str) -> Option<String> {
    match file_path(uri) {
        Some(path) => path.into_os_string().into_string().ok(),
        None => Some(uri.to_owned()),
    }
}

/// Show `notice` to the client as a warning message.
fn show_warning(out: &Sender<Message>, notice: &Notice) {
    notify(
        out,
        "window/showMessage",
        &ShowMessageParams {
            typ: MessageType::WARNING,
            message: notice.message.as_str().to_owned(),
        },
    );
}

/// How config failures relate to the ones shown.
#[derive(Clone, Copy)]
enum Shown {
    /// They are all there are: a file that showed one before and has none now is cleared.
    /// They are the failures of the reload that began the load it names, or of the startup.
    Replace(Option<u64>),
    /// They join the ones shown. They were drained under the load it names: one drained
    /// before the last reload began is stale, and one drained while a reload runs waits for
    /// that reload.
    Join(u64),
}

/// Publish each config failure on the file that failed, the first one for each file, as
/// `how` says, after clearing the files in `cleared`, which a later read found without a
/// failure. The publication is one step under the lock of the failures shown, which a
/// reload takes to mark that it runs and to replace them, so a stale failure never follows
/// the reload's, and a fresh one never goes before the reload's and is cleared by it.
fn show_config_failures(
    shared: &Shared,
    failures: &[ConfigFailure],
    cleared: &[PathBuf],
    how: Shown,
    out: &Sender<Message>,
) {
    let mut shown = shared
        .config_shown
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let shown = &mut *shown;
    let mut failures: Vec<&ConfigFailure> = failures.iter().collect();
    let held = std::mem::take(&mut shown.held);
    match how {
        Shown::Join(load) => {
            shown.held = held;
            if shown.reloading {
                let cleared = cleared.iter().cloned().map(Held::Cleared);
                let failed = failures.into_iter().cloned().map(Held::Failure);
                shown
                    .held
                    .extend(cleared.chain(failed).map(|held| (load, held)));
                return;
            }
            if shown.applied.is_some_and(|applied| load < applied) {
                return;
            }
            clear_shown(shown, cleared, out);
        }
        Shown::Replace(load) => {
            for (_, held) in held.iter().filter(|(at, _)| Some(*at) == load) {
                match held {
                    Held::Failure(failure) => failures.push(failure),
                    Held::Cleared(path) => failures.retain(|f| f.path != *path),
                }
            }
            if load.is_some() {
                shown.applied = load;
                shown.reloading = false;
            }
        }
    }
    publish_failures(shown, &failures, how, shared.encoding, out);
}

/// Publish an empty list on each file of `cleared` that shows a failure in `shown`, and forget
/// that failure.
fn clear_shown(shown: &mut ConfigShown, cleared: &[PathBuf], out: &Sender<Message>) {
    for path in cleared {
        let uri = file_uri(path);
        if shown.uris.remove(&uri).is_some() {
            publish(out, &uri, None, Vec::new());
        }
    }
}

/// Publish `failures` on their files and record them in `shown`, as `how` says: see
/// [`show_config_failures`].
fn publish_failures(
    shown: &mut ConfigShown,
    failures: &[&ConfigFailure],
    how: Shown,
    encoding: PositionEncoding,
    out: &Sender<Message>,
) {
    let mut now = BTreeMap::new();
    for &failure in failures {
        let uri = file_uri(&failure.path);
        if now.contains_key(&uri) {
            continue;
        }
        let diagnostic = failure_diagnostic(failure, encoding);
        // A catalogue that the worker builds again under the same load fails the same way:
        // a joining failure that is shown already is not shown twice.
        let repeat = matches!(how, Shown::Join(_)) && shown.uris.get(&uri) == Some(&diagnostic);
        if !repeat {
            publish(out, &uri, None, vec![diagnostic.clone()]);
        }
        now.insert(uri, diagnostic);
    }
    if matches!(how, Shown::Replace(_)) {
        for old in shown.uris.keys().filter(|old| !now.contains_key(*old)) {
            publish(out, old, None, Vec::new());
        }
        shown.uris = now;
    } else {
        shown.uris.extend(now);
    }
}

/// The diagnostic that shows `failure` on its file.
fn failure_diagnostic(failure: &ConfigFailure, encoding: PositionEncoding) -> Diagnostic {
    let at = failure_position(failure, encoding);
    Diagnostic {
        range: Range::new(at, at),
        severity: Some(DiagnosticSeverity::ERROR),
        code: Some(NumberOrString::String(failure.code.clone())),
        source: Some("slopvac".to_owned()),
        message: failure.message.clone(),
        ..Diagnostic::default()
    }
}

/// Where the failure is in its file, in the unit the client negotiated. The file start when
/// the failure has no position, or one the text cannot hold.
fn failure_position(failure: &ConfigFailure, encoding: PositionEncoding) -> Position {
    failure
        .position
        .and_then(|position| {
            let (line, character) = position.lsp(encoding);
            Some(Position::new(
                u32::try_from(line).ok()?,
                u32::try_from(character).ok()?,
            ))
        })
        .unwrap_or_default()
}

fn notify<P: serde::Serialize>(out: &Sender<Message>, method: &str, params: &P) -> bool {
    let note = Notification::new(method.to_owned(), params);
    out.send(Message::Notification(note)).is_ok()
}

fn publish(out: &Sender<Message>, uri: &str, version: Option<i32>, diagnostics: Vec<Diagnostic>) {
    let Ok(uri) = uri.parse::<Uri>() else { return };
    notify(
        out,
        "textDocument/publishDiagnostics",
        &PublishDiagnosticsParams {
            uri,
            diagnostics,
            version,
        },
    );
}

/// Lints queued documents. It exits when every sender is gone.
fn worker(shared: &Shared, jobs: &Receiver<String>, out: &Sender<Message>) {
    while let Ok(first) = jobs.recv() {
        let mut batch: Vec<String> = vec![first];
        let mut seen: HashSet<String> = batch.iter().cloned().collect();
        for uri in jobs.try_iter() {
            if seen.insert(uri.clone()) {
                batch.push(uri);
            }
        }
        for uri in batch {
            let Some((text, analysis)) = shared.analysis(&uri) else {
                continue;
            };
            let diagnostics = shared.diagnostics(&text, &analysis);
            // Check and queue under one lock: a close that follows queues its clear after
            // this message, and a close that came first has removed the document. Only the
            // queue is touched here, never the transport.
            let docs = shared.docs();
            if docs
                .get(&uri)
                .is_some_and(|d| d.generation == analysis.generation)
                && shared.settled(analysis.epoch)
            {
                if let Some(hook) = &shared.hook {
                    hook(&uri);
                }
                publish(out, &uri, Some(analysis.version), diagnostics);
            }
        }
        show_found(shared, out);
    }
}

/// Show what linting found about the configs of the documents: their warnings, the configs
/// that fail, and the files to watch.
fn show_found(shared: &Shared, out: &Sender<Message>) {
    for notice in shared.linter.take_notices() {
        show_warning(out, &notice);
    }
    let drained = shared.linter.take_failures();
    if !drained.failures.is_empty() || !drained.cleared.is_empty() {
        show_config_failures(
            shared,
            &drained.failures,
            &drained.cleared,
            Shown::Join(drained.load),
            out,
        );
    }
    sync_watch(shared, out);
}

/// The paths of the config files among `changes`, or `None` when no change concerns one.
fn config_changes(shared: &Shared, changes: &[FileEvent]) -> Option<Vec<PathBuf>> {
    let paths: Vec<PathBuf> = changes
        .iter()
        .filter(|c| shared.is_config(c.uri.as_str()))
        .filter_map(|c| file_path(c.uri.as_str()))
        .collect();
    (!paths.is_empty()).then_some(paths)
}

fn main_loop(
    shared: &Shared,
    connection: &Connection,
    jobs: &Sender<String>,
    queue: &Sender<Message>,
) -> Result<Exit, ServerError> {
    for message in &connection.receiver {
        match message {
            Message::Request(req) => {
                if connection
                    .handle_shutdown(&req)
                    .map_err(ServerError::protocol)?
                {
                    return Ok(Exit::AfterShutdown);
                }
                let response = handle_request(shared, req);
                connection
                    .sender
                    .send(Message::Response(response))
                    .map_err(|_| ServerError::Closed)?;
            }
            Message::Notification(note) if note.method == "exit" => {
                return Ok(Exit::WithoutShutdown);
            }
            Message::Notification(note) => {
                handle_notification(shared, note, jobs, queue);
            }
            Message::Response(response) => answered(shared, &response, jobs, queue),
        }
    }
    Ok(Exit::WithoutShutdown)
}

fn handle_notification(
    shared: &Shared,
    note: Notification,
    jobs: &Sender<String>,
    out: &Sender<Message>,
) {
    match note.method.as_str() {
        "textDocument/didOpen" => {
            if let Ok(p) = serde_json::from_value::<DidOpenTextDocumentParams>(note.params) {
                let uri = p.text_document.uri.as_str().to_owned();
                // A config file is not prose. Its diagnostics come from the reload.
                if shared.is_config(&uri) {
                    return;
                }
                if refuse_oversize(
                    shared,
                    out,
                    &uri,
                    p.text_document.version,
                    &p.text_document.text,
                ) {
                    return;
                }
                shared.set(&uri, p.text_document.version, p.text_document.text);
                let _ = jobs.send(uri);
            }
        }
        "textDocument/didChange" => {
            if let Ok(p) = serde_json::from_value::<DidChangeTextDocumentParams>(note.params) {
                // Full sync: the last change event holds the whole text.
                if let Some(change) = p.content_changes.into_iter().next_back() {
                    let uri = p.text_document.uri.as_str().to_owned();
                    if shared.is_config(&uri) {
                        return;
                    }
                    // Only full sync is advertised. Applying a ranged event as the whole text
                    // would lint a fragment, so the document is refused until a full change.
                    if change.range.is_some() {
                        refuse(
                            shared,
                            out,
                            &uri,
                            p.text_document.version,
                            LspMessage::ChangeRanged.code(),
                            render(&LspMessage::ChangeRanged),
                        );
                        return;
                    }
                    if refuse_oversize(shared, out, &uri, p.text_document.version, &change.text) {
                        return;
                    }
                    shared.set(&uri, p.text_document.version, change.text);
                    let _ = jobs.send(uri);
                }
            }
        }
        "textDocument/didSave" => {
            if let Ok(p) = serde_json::from_value::<DidSaveTextDocumentParams>(note.params) {
                let uri = p.text_document.uri.as_str().to_owned();
                if shared.is_config(&uri) {
                    reload(
                        shared,
                        &file_path(&uri).into_iter().collect::<Vec<_>>(),
                        jobs,
                        out,
                    );
                    return;
                }
                // Saving relints even when the text did not change, so a changed config or
                // rule set shows up.
                shared.invalidate(&uri);
                let _ = jobs.send(uri);
            }
        }
        "workspace/didChangeWatchedFiles" => {
            if let Ok(p) = serde_json::from_value::<DidChangeWatchedFilesParams>(note.params)
                && let Some(changed) = config_changes(shared, &p.changes)
            {
                reload(shared, &changed, jobs, out);
            }
        }
        "textDocument/didClose" => {
            if let Ok(p) = serde_json::from_value::<DidCloseTextDocumentParams>(note.params) {
                let uri = p.text_document.uri.as_str().to_owned();
                let mut docs = shared.docs();
                docs.remove(&uri);
                publish(out, &uri, None, Vec::new());
            }
        }
        _ => {}
    }
}

/// Refuse a document over the document cap: drop it, and publish the `document-too-large`
/// notice in place of findings. The session goes on. `true` when the text was refused.
fn refuse_oversize(
    shared: &Shared,
    out: &Sender<Message>,
    uri: &str,
    version: i32,
    text: &str,
) -> bool {
    let cap = slopvac_fs::MAX_DOCUMENT_BYTES;
    if text.len() as u64 <= cap {
        return false;
    }
    let name = uri.rsplit('/').next().unwrap_or_default();
    let refusal = slopvac_config::document_size_message(slopvac_sanitize::line(name), cap);
    refuse(
        shared,
        out,
        uri,
        version,
        refusal.code(),
        refusal.to_string(),
    );
    true
}

/// Drop the document at `uri` and publish one error diagnostic, `code` with `message`, in
/// place of its findings. The session goes on.
fn refuse(
    shared: &Shared,
    out: &Sender<Message>,
    uri: &str,
    version: i32,
    code: &str,
    message: String,
) {
    shared.docs().remove(uri);
    publish(
        out,
        uri,
        Some(version),
        vec![Diagnostic {
            range: Range::new(Position::new(0, 0), Position::new(0, 0)),
            severity: Some(DiagnosticSeverity::ERROR),
            code: Some(NumberOrString::String(code.to_owned())),
            source: Some("slopvac".to_owned()),
            message,
            ..Diagnostic::default()
        }],
    );
}

fn handle_request(shared: &Shared, req: Request) -> Response {
    let Request { id, method, params } = req;
    match method.as_str() {
        "textDocument/hover" => match serde_json::from_value::<HoverParams>(params) {
            Ok(p) => ok(id, &hover(shared, &p)),
            Err(e) => invalid(id, "textDocument/hover", &e),
        },
        "textDocument/codeAction" => match serde_json::from_value::<CodeActionParams>(params) {
            Ok(p) => ok(id, &code_actions(shared, &p)),
            Err(e) => invalid(id, "textDocument/codeAction", &e),
        },
        _ => Response::new_err(
            id,
            ErrorCode::MethodNotFound as i32,
            render(&LspMessage::MethodUnsupported { method }),
        ),
    }
}

fn ok<T: serde::Serialize>(id: RequestId, result: &T) -> Response {
    Response::new_ok(id, result)
}

/// An invalid-params response. The parser's text quotes the rejected value, so the message
/// carries only its category and position.
fn invalid(id: RequestId, method: &str, error: &serde_json::Error) -> Response {
    Response::new_err(
        id,
        ErrorCode::InvalidParams as i32,
        render(&LspMessage::params_invalid(method, error)),
    )
}

fn hover(shared: &Shared, p: &HoverParams) -> Option<Hover> {
    let at = p.text_document_position_params.position;
    let uri = p.text_document_position_params.text_document.uri.as_str();
    let (text, analysis) = shared.analysis(uri)?;
    let index = SourceIndex::buffer(&text);
    let probe = Range::new(at, at);
    let mut sections = Vec::new();
    let mut range = None;
    for item in &analysis.items {
        let Some(r) = item_range(&index, item, shared.encoding) else {
            continue;
        };
        // A whole-document item has no extent to hover over.
        if item.span.is_some() && touches(r, probe) {
            sections.push(item.hover.clone());
            range.get_or_insert(r);
        }
    }
    if sections.is_empty() {
        return None;
    }
    Some(Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: sections.join("\n\n---\n\n"),
        }),
        range,
    })
}

fn code_actions(shared: &Shared, p: &CodeActionParams) -> Vec<CodeActionOrCommand> {
    if let Some(only) = &p.context.only
        && !only.iter().any(|k| {
            k.as_str().is_empty() || CodeActionKind::QUICKFIX.as_str().starts_with(k.as_str())
        })
    {
        return Vec::new();
    }
    let Some((text, analysis)) = shared.analysis(p.text_document.uri.as_str()) else {
        return Vec::new();
    };
    let index = SourceIndex::buffer(&text);
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut actions = Vec::new();
    for item in &analysis.items {
        let Some(range) = item_range(&index, item, shared.encoding) else {
            continue;
        };
        if !touches(range, p.range) {
            continue;
        }
        let diagnostic = diagnostic(item, range);
        if let Some(edits) = fix_edits(&index, item, shared.encoding) {
            actions.push(action(
                render(&LspMessage::ActionFix {
                    code: item.code.clone(),
                }),
                &p.text_document.uri,
                edits,
                &diagnostic,
                true,
            ));
        }
        if let Some(rule) = item.rule.as_ref() {
            let line = range.start.line;
            let site = line_start_offset(&text, line);
            for reason in shared.linter.allow_reasons(
                &document_path(p.text_document.uri.as_str()).unwrap_or_default(),
                &text,
                site,
                rule,
            ) {
                let Some(mut directive) = checked_allow_directive(rule.as_str(), &reason) else {
                    continue;
                };
                let at = Position::new(line, 0);
                directive.push_str(newline);
                actions.push(action(
                    render(&LspMessage::ActionAllow {
                        rule: rule.to_string(),
                        reason,
                    }),
                    &p.text_document.uri,
                    vec![TextEdit::new(Range::new(at, at), directive)],
                    &diagnostic,
                    false,
                ));
            }
        }
    }
    actions
}

/// Byte offset of the start of zero-based `line`. Lines end at LF, CRLF or a lone CR.
fn line_start_offset(text: &str, line: u32) -> usize {
    let bytes = text.as_bytes();
    let (mut start, mut i, mut seen) = (0, 0, 0);
    while seen < line && i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                seen += 1;
                start = i + 1;
            }
            b'\r' => {
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                seen += 1;
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    start
}

fn fix_edits(
    index: &SourceIndex<'_>,
    item: &Item,
    encoding: PositionEncoding,
) -> Option<Vec<TextEdit>> {
    item.fix
        .as_ref()?
        .iter()
        .map(|e| {
            Some(TextEdit::new(
                span_range(index, e.span, encoding)?,
                e.text.clone(),
            ))
        })
        .collect()
}

fn action(
    title: String,
    uri: &Uri,
    edits: Vec<TextEdit>,
    diagnostic: &Diagnostic,
    preferred: bool,
) -> CodeActionOrCommand {
    CodeActionOrCommand::CodeAction(CodeAction {
        title,
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diagnostic.clone()]),
        edit: Some(WorkspaceEdit {
            changes: Some(HashMap::from([(uri.clone(), edits)])),
            ..WorkspaceEdit::default()
        }),
        is_preferred: Some(preferred),
        ..CodeAction::default()
    })
}

fn diagnostic(item: &Item, range: Range) -> Diagnostic {
    Diagnostic {
        range,
        severity: Some(match item.severity {
            Severity::Error => DiagnosticSeverity::ERROR,
            Severity::Warning => DiagnosticSeverity::WARNING,
            Severity::Suggestion => DiagnosticSeverity::INFORMATION,
        }),
        code: Some(NumberOrString::String(item.code.clone())),
        source: Some("slopvac".to_owned()),
        message: item.message.clone(),
        ..Diagnostic::default()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod glob_tests {
    use std::os::unix::ffi::OsStrExt;

    use super::*;

    #[test]
    fn a_name_that_is_not_utf_8_is_registered_with_a_star_for_the_bad_bytes() {
        let path = Path::new(OsStr::from_bytes(b"/w/[a]-\xff\xfe.toml"));
        assert_eq!(literal_glob(path), "/w/[[]a[]]-*.toml");
    }
}
