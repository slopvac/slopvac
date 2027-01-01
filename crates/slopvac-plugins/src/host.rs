//! The plugin host: spawn, handshake, requests with deadlines, shutdown.
//!
//! No async runtime. Each plugin has five threads: a reader that parses
//! frames and routes responses by request id, a writer fed by a bounded
//! channel, a stderr drain, a waiter that reaps the child and a watchdog for
//! the lifetime cap and stalled frames. Each caller waits on its request's
//! ordering point, a `Call`, against a wall-clock deadline.
//!
//! On Unix the plugin starts through the [`launch`](crate::launch) launcher,
//! which sets its resource limits and, on Linux, keeps the plugin's orphaned
//! descendants below the group leader.
//!
//! Teardown has one owner, the plugin's `process::Group`. The waiter sees the
//! leader exit without reaping it, tears the group down (stop, walk, kill; see
//! `process`), reaps the leader and only then unregisters the group from
//! `kill_all_live`. Every other kill goes through the same group lock and
//! does nothing once the leader is reaped. The
//! waiter drives teardown even if a descendant keeps standard output open and
//! the reader never sees end of stream. Dropping a plugin waits for the reap,
//! up to five seconds after the kill.

use std::collections::{HashMap, VecDeque};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::budget::RunBudget;
use crate::error::{PluginError, Refusal, StartError};
use crate::frame::{FrameError, frame_header, read_frame_with};
use crate::hooks::{checked, parse_error_object};
use crate::in_flight::{InFlightBudget, Reservation};
use crate::launch::Launcher;
use crate::messages::host::{self as messages, HostPhrase, HostText};
use crate::messages::trust::StrictPhrase;
use crate::process::{Group, Leader, LeaderWait, TableSource, Teardown};
use crate::protocol::{
    CancelParams, FEATURE_DOCUMENT_PATH, HookDecl, HookKind, HostCapabilities, HostInfo,
    HostLimits, InitializeParams, InitializeResult, InitializedParams, MIN_PROTOCOL_VERSION,
    NameVersion, Notification, PROTOCOL_VERSION, PluginDeclaration, Request, RequestId,
    encode_capped, method,
};
use crate::redacted::EnvValue;
use crate::run_copy::RunCopy;
use crate::strict::{self, Overflow};

pub use slopvac_plugin::{MAX_REQUEST_ID, MIN_MESSAGE_BYTES, PRE_INIT_MAX_BODY};
const STDERR_RING: usize = 64 * 1024;
const STDERR_SHOWN: usize = 4 * 1024;
/// Longest stderr line logged; the rest of a longer line is dropped.
const STDERR_LOG_LINE: usize = 4 * 1024;
/// The `tracing` target of the plugin stderr lines logged under `SLOPVAC_LOG`.
pub const STDERR_LOG_TARGET: &str = "slopvac_plugins::stderr";
/// How long shutdown and a drop wait for a killed leader to be reaped and for the cleanup
/// after the reap, such as the removal of the run copy. A leader that is still unreaped after
/// this stays registered for `kill_all_live`.
const REAP_WAIT: Duration = Duration::from_secs(5);
/// How long shutdown waits for the output readers to reach end of stream.
const DRAIN_WAIT: Duration = Duration::from_millis(500);

/// Timers from plugin-protocol.md section 6.3. Zero is invalid.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    /// `initialize` reply.
    pub initialize: Duration,
    /// Any hook request except a provider.
    pub hook: Duration,
    /// `provider/complete`.
    pub provider: Duration,
    /// Wait for the answer to a cancelled request.
    pub cancel_grace: Duration,
    /// `shutdown` reply.
    pub shutdown: Duration,
    /// Exit after `exit`.
    pub exit: Duration,
    /// No bytes for this long in the middle of a frame, with no request in
    /// flight, is a `plugin-protocol-violation`.
    pub stalled_frame: Duration,
}

impl Timeouts {
    /// When a request of `kind` that starts at `start` runs out of time (section 6.3): a
    /// provider gets `provider`, every other hook gets `hook`.
    pub(crate) fn deadline_from(&self, start: Instant, kind: HookKind) -> Instant {
        let timeout = if kind == HookKind::Provider {
            self.provider
        } else {
            self.hook
        };
        start + timeout
    }
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            initialize: Duration::from_secs(10),
            hook: Duration::from_secs(30),
            provider: Duration::from_secs(120),
            cancel_grace: Duration::from_secs(2),
            shutdown: Duration::from_secs(3),
            exit: Duration::from_secs(2),
            stalled_frame: Duration::from_secs(10),
        }
    }
}

/// Per-run caps from the threat model, section 5.5, and the resource limits
/// of each plugin process (P6, NEW-3).
///
/// The resource limits apply on Unix, through the [`launch`](crate::launch)
/// launcher. Each process of the plugin gets them, not the plugin as a whole.
/// Their defaults are the approved values of threat-model.md section 5.5.
/// They are fixed in 3.0: no configuration key changes them.
#[derive(Debug, Clone, Copy)]
pub struct RunCaps {
    /// Unsolicited messages and unmatched responses before a kill.
    pub unsolicited_messages: u32,
    /// Bytes read from standard output.
    pub stdout_bytes: u64,
    /// Bytes read from standard error.
    pub stderr_bytes: u64,
    /// Wall-clock time per plugin.
    pub wall_clock: Duration,
    /// CPU time per process, in whole seconds rounded up: SIGXCPU at the
    /// limit and SIGKILL a second later.
    pub cpu_time: Duration,
    /// Open files per process.
    pub open_files: u64,
    /// Largest file a process may write, in bytes.
    pub file_size: u64,
    /// Data limit per process in bytes, on Linux only. macOS enforces no
    /// memory limit (residual R2).
    pub memory: u64,
}

impl Default for RunCaps {
    fn default() -> Self {
        Self {
            unsolicited_messages: 1000,
            stdout_bytes: 512 << 20,
            stderr_bytes: 128 << 20,
            wall_clock: Duration::from_mins(30),
            cpu_time: Duration::from_mins(30),
            open_files: 1024,
            file_size: 256 << 20,
            memory: 4 << 30,
        }
    }
}

/// Test seam: called with a number. The standard error reader passes the plugin's running
/// byte count, after each read and before the read is charged; the reply seam passes a
/// request id.
#[doc(hidden)]
#[derive(Clone)]
pub struct ReadHook(Arc<dyn Fn(u64) + Send + Sync>);

impl ReadHook {
    /// Wrap `f`.
    pub fn new(f: impl Fn(u64) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

impl std::fmt::Debug for ReadHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReadHook")
    }
}

/// Test seam: called by [`Plugin::shutdown`] once the leader is reaped,
/// just before it starts the wait for the output readers.
#[doc(hidden)]
#[derive(Clone)]
pub struct DrainHook(Arc<dyn Fn() + Send + Sync>);

impl DrainHook {
    /// Wrap `f`.
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    /// Run the hook.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn call(&self) {
        (self.0)();
    }
}

impl std::fmt::Debug for DrainHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DrainHook")
    }
}

/// Test seam: called by the waiter once it has reaped the leader, with the removal of the run
/// copy, which the hook runs. A production build has no such type.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Clone)]
pub struct CleanupHook(Arc<dyn Fn(CopyRemoval) + Send + Sync>);

/// The removal of the run copy, which a [`CleanupHook`] runs.
#[cfg(any(test, feature = "test-support"))]
type CopyRemoval = Box<dyn FnOnce()>;

#[cfg(any(test, feature = "test-support"))]
impl CleanupHook {
    /// Wrap `f`.
    pub fn new(f: impl Fn(CopyRemoval) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

#[cfg(any(test, feature = "test-support"))]
impl std::fmt::Debug for CleanupHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CleanupHook")
    }
}

/// What the debug log keeps of a plugin's standard error (plugin-protocol.md section 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum StderrLog {
    /// Each line, escaped to stay on one line.
    #[default]
    Lines,
    /// The length in bytes of each line, and none of its text, for a plugin whose standard
    /// error can quote the document it received (policies.md section 1.7).
    Lengths,
}

/// What the host offers and proposes.
#[derive(Debug, Clone)]
pub struct HostConfig {
    /// Host name for `hostInfo`.
    pub host_name: String,
    /// Host version for `hostInfo`.
    pub host_version: String,
    /// Offline mode, from every source (flag, environment, config, sticky state).
    pub offline: bool,
    /// Hook kinds the host can call.
    pub hook_kinds: Vec<HookKind>,
    /// Features the host grants.
    pub features: Vec<String>,
    /// Proposed `maxMessageBytes`.
    pub max_message_bytes: usize,
    /// Proposed `maxBatchDocuments`.
    pub max_batch_documents: usize,
    /// Ceiling for the plugin's `maxInFlight`.
    pub max_in_flight: usize,
    /// Timers.
    pub timeouts: Timeouts,
    /// Run caps.
    pub caps: RunCaps,
    /// Whole-run budget. Clones of one config share it, so every plugin
    /// started from them draws on the same counters.
    pub budget: Arc<RunBudget>,
    /// Test seam: the in-flight budget for binary requests (plugin-protocol.md section 5.5.6).
    /// The default is the one budget of the process, [`InFlightBudget::host`]. A production
    /// build has no such field, so every plugin there draws on the host budget.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub binary_budget: Arc<InFlightBudget>,
    /// The program that starts each plugin on Unix.
    pub launcher: Launcher,
    /// What the debug log keeps of the plugin's standard error.
    pub stderr_log: StderrLog,
    /// Test seam: where a teardown reads the process table. `None`, the
    /// default, means `/bin/ps`; production code never sets it.
    #[doc(hidden)]
    pub process_table: Option<TableSource>,
    /// Test seam: how long the Linux launcher may spend clearing what a
    /// plugin left behind. Production keeps two seconds.
    #[doc(hidden)]
    pub launcher_sweep: Duration,
    /// Test seam: a pause between the `initialize` reply and installing the
    /// negotiated limits. Production keeps zero.
    #[doc(hidden)]
    pub limits_pause: Duration,
    /// Test seam for the standard error reader; production code never sets it.
    #[doc(hidden)]
    pub stderr_read_hook: Option<ReadHook>,
    /// Test seam for the start of the shutdown drain; production code never sets it.
    #[doc(hidden)]
    pub drain_hook: Option<DrainHook>,
    /// Test seam: called by [`Plugin::shutdown`] just before it registers the
    /// `shutdown` request; production code never sets it.
    #[doc(hidden)]
    pub shutdown_request_hook: Option<DrainHook>,
    /// Test seam: called once an end of the stream or of the process during
    /// shutdown has failed the waiting requests; production code never sets it.
    #[doc(hidden)]
    pub release_hook: Option<DrainHook>,
    /// Test seam: called by [`Plugin::binary_extract`] while it holds its in-flight
    /// reservation, before it encodes the file. A production build has no such field.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub binary_reserved_hook: Option<DrainHook>,
    /// Test seam: called by the reader with the id of a request once it has matched the reply
    /// to that waiting request, just after it has stamped and queued the reply for the caller.
    /// A production build has no such field.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub reply_hook: Option<ReadHook>,
    /// Test seam: called by the caller of a binary request with its id once it has classified
    /// the reply as in time, just before it waits for the request's write. A production build
    /// has no such field.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub in_time_hook: Option<ReadHook>,
    /// Test seam: called by the caller of a request with its id once the frame is queued, just
    /// before it waits for the reply, an explicit cancel or the deadline. A test can hold the
    /// caller there until all three are ready. A production build has no such field.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub wait_hook: Option<ReadHook>,
    /// Test seam: called by [`Plugin::cancel_pending`] before it reaches the waiting requests,
    /// so a test can hold the cancel there while other events happen. A production build has
    /// no such field.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub cancel_hook: Option<DrainHook>,
    /// Test seam: called by the writer with the size of each frame it takes from the queue,
    /// before its first write, so a test can hold a frame there. A production build has no
    /// such field.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub write_hook: Option<ReadHook>,
    /// Test seam: called by the writer with the number of bytes of each write that reached the
    /// plugin's standard input. A production build has no such field.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub written_hook: Option<ReadHook>,
    /// Test seam: called by the waiter with the removal of the run copy, once it has reaped the
    /// leader. A production build has no such field.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub cleanup_hook: Option<CleanupHook>,
    /// Test seam: called on the thread that looks up the interpreter of a `#!` line, before the
    /// lookup, so a test can hold the lookup as a mount that does not answer would. A
    /// production build has no such field.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub interpreter_lookup_hook: Option<DrainHook>,
    /// Test seam: how long shutdown and a drop wait for the reap and the cleanup after it, from
    /// the start of the wait. Shutdown gives the reap itself five seconds whatever this says. A
    /// production build has no such field and keeps five seconds.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub cleanup_wait: Duration,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            host_name: "slopvac".into(),
            host_version: env!("CARGO_PKG_VERSION").into(),
            offline: false,
            hook_kinds: HookKind::ALL.to_vec(),
            features: vec![FEATURE_DOCUMENT_PATH.into()],
            max_message_bytes: usize::try_from(slopvac_plugin::DEFAULT_MAX_MESSAGE_BYTES)
                .unwrap_or(usize::MAX),
            max_batch_documents: 64,
            max_in_flight: slopvac_plugin::MAX_IN_FLIGHT_CEILING,
            timeouts: Timeouts::default(),
            caps: RunCaps::default(),
            budget: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            binary_budget: InFlightBudget::host(),
            launcher: Launcher::CurrentExe,
            stderr_log: StderrLog::default(),
            process_table: None,
            launcher_sweep: Duration::from_secs(2),
            limits_pause: Duration::ZERO,
            stderr_read_hook: None,
            drain_hook: None,
            shutdown_request_hook: None,
            release_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            binary_reserved_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            reply_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            in_time_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            wait_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            cancel_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            write_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            written_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            cleanup_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            interpreter_lookup_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            cleanup_wait: REAP_WAIT,
        }
    }
}

/// How to start one plugin, from its trusted manifest.
#[derive(Debug, Clone)]
pub struct PluginSpec {
    /// Name used in diagnostics.
    pub name: String,
    /// Absolute path of the program inside the verified tree.
    pub program: PathBuf,
    /// Arguments from the manifest.
    pub args: Vec<String>,
    /// Working directory: the plugin's own installed directory.
    pub cwd: PathBuf,
    /// The hashed declaration.
    pub declaration: PluginDeclaration,
    /// `PATH` for the child. The host's own `PATH` is never inherited.
    pub path_env: String,
    /// Extra variables the manifest names and the user allowed. `Debug` shows the names only.
    pub env: Vec<(String, EnvValue)>,
}

/// Where a checked plugin starts: the program and the working directory that its
/// [`SpawnGate`] chose.
///
/// The host spawns from these, never from the spec's own paths. A launch from a private copy
/// of the tree owns that copy. The host hands it to the waiter, which drops it once it has
/// reaped the plugin.
#[derive(Debug)]
#[non_exhaustive]
pub struct Launch {
    program: PathBuf,
    cwd: PathBuf,
    /// Dropping it removes the copy.
    copy: Option<RunCopy>,
}

impl Launch {
    /// Start the program and working directory that `spec` names, as they are.
    #[must_use]
    pub fn as_named(spec: &PluginSpec) -> Self {
        Self {
            program: spec.program.clone(),
            cwd: spec.cwd.clone(),
            copy: None,
        }
    }

    /// Start `program` in the private copy `copy`, which becomes the working directory.
    pub(crate) fn from_copy(program: PathBuf, copy: RunCopy) -> Self {
        Self {
            program,
            cwd: copy.tree().to_owned(),
            copy: Some(copy),
        }
    }

    /// Take the private copy out, so its owner decides when it goes.
    fn take_copy(&mut self) -> Option<RunCopy> {
        self.copy.take()
    }

    /// The program to run.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The working directory of the plugin.
    #[must_use]
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }
}

/// The pre-spawn check that backs plugin-protocol.md section 4.3.
///
/// [`crate::trust::TrustGate`] is the production implementation: it recomputes
/// the tree hash and checks the trust hash (`slopvac plugins trust`) and the
/// revocation list before every spawn. Signatures are verified earlier, at sync.
pub trait SpawnGate: Send + Sync {
    /// Refuse the spawn with [`PluginError::Untrusted`] or
    /// [`PluginError::HashMismatch`], or allow it and say where it starts.
    ///
    /// # Errors
    /// Any reason the plugin must not run.
    fn check(&self, spec: &PluginSpec) -> Result<Launch, PluginError>;
}

/// Allocates request ids: 1 up to a maximum, never reused, never wrapped.
#[derive(Debug)]
pub struct IdAllocator {
    next: AtomicU64,
    max: u64,
}

impl IdAllocator {
    /// Allocator that ends after `max`.
    #[must_use]
    pub fn with_max(max: u64) -> Self {
        Self {
            next: AtomicU64::new(1),
            max,
        }
    }

    /// The next id.
    ///
    /// # Errors
    /// [`PluginError::RequestIdExhausted`] after the maximum.
    pub fn next_id(&self) -> Result<u64, PluginError> {
        self.next
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |c| {
                (c <= self.max).then_some(c + 1)
            })
            .map_err(|_| PluginError::RequestIdExhausted)
    }
}

type Reply = Result<Wire, PluginError>;

/// A request's result as the plugin sent it, and where it held a number that no finite `f64`
/// holds. A typed reader reads it through [`crate::hooks::checked`].
#[derive(Debug, Clone)]
pub(crate) struct Wire {
    /// The result, with `null` at each place in `overflow`.
    pub(crate) value: Value,
    /// The out-of-range numbers, relative to `value`.
    pub(crate) overflow: Overflow,
}

impl Wire {
    /// Run `read` on the whole result, through [`crate::hooks::checked`].
    pub(crate) fn read<T>(
        &self,
        read: impl Fn(&Value) -> Result<T, PluginError>,
    ) -> Result<T, PluginError> {
        crate::hooks::checked(&self.value, &self.overflow, read)
    }

    /// Whether the result is a written `null`, not the stand-in for an out-of-range number.
    fn is_null(&self) -> bool {
        self.value.is_null() && self.overflow.is_empty()
    }
}

impl From<Value> for Wire {
    fn from(value: Value) -> Self {
        Self {
            value,
            overflow: Overflow::default(),
        }
    }
}

/// A request's place in the pending map. Its drop ends the registration, so every return of
/// the call removes the entry. Ids are never reused, so the removal reaches no other request.
struct Registration<'a> {
    pending: &'a Mutex<HashMap<u64, Arc<Call>>>,
    id: u64,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        lock(self.pending).remove(&self.id);
    }
}

/// The failure that ended a plugin, and whether its reason quotes the plugin's own output, as
/// the refusal of a malformed frame or message does, so a report shows it without the reason.
struct Ended {
    error: PluginError,
    quotes_output: bool,
}

struct Shared {
    name: String,
    group: Arc<Group>,
    pending: Mutex<HashMap<u64, Arc<Call>>>,
    dead: Mutex<Option<Ended>>,
    max_body: AtomicUsize,
    shutting_down: AtomicBool,
    frames: Mutex<Option<Sender<Outgoing>>>,
    stderr: Mutex<VecDeque<u8>>,
    stderr_done: Receiver<()>,
    /// Disconnects when the standard output reader has ended.
    reader_done: Receiver<()>,
    caps: RunCaps,
    budget: Arc<RunBudget>,
    stderr_read_hook: Option<ReadHook>,
    drain_hook: Option<DrainHook>,
    shutdown_request_hook: Option<DrainHook>,
    release_hook: Option<DrainHook>,
    #[cfg(any(test, feature = "test-support"))]
    reply_hook: Option<ReadHook>,
    #[cfg(any(test, feature = "test-support"))]
    in_time_hook: Option<ReadHook>,
    #[cfg(any(test, feature = "test-support"))]
    wait_hook: Option<ReadHook>,
    #[cfg(any(test, feature = "test-support"))]
    cancel_hook: Option<DrainHook>,
    /// The end that failed the waiting requests during shutdown. Set and read under the
    /// `pending` lock, so a request that registers after the end still sees it.
    released: Mutex<Option<PluginError>>,
    stderr_log: StderrLog,
    /// The plugin receives variables, so its standard error reaches no message and no log
    /// line as text (config.md, section 1.3.1).
    stderr_withheld: bool,
    /// The plugin wrote to standard error while [`Self::stderr_withheld`] held.
    stderr_seen: AtomicBool,
    exit_timeout: Duration,
    /// How long shutdown and a drop wait for the reap and the cleanup after it: [`REAP_WAIT`],
    /// or the test seam `HostConfig::cleanup_wait`.
    cleanup_wait: Duration,
    stream: Activity,
}

/// What the reader has seen of standard output, for the stalled-frame rule.
struct Activity {
    /// Bytes read from the pipe.
    read: AtomicU64,
    /// Bytes that complete frames consumed. Fewer than `read` means a frame
    /// has started and not ended.
    framed: AtomicU64,
    /// When the last byte arrived.
    last: Mutex<Instant>,
    /// The reader is blocked on the pipe. Bytes it has buffered but not
    /// parsed yet, for example while it waits for the negotiated limits,
    /// are no stalled frame.
    reading: AtomicBool,
}

impl Activity {
    fn new() -> Self {
        Self {
            read: AtomicU64::new(0),
            framed: AtomicU64::new(0),
            last: Mutex::new(Instant::now()),
            reading: AtomicBool::new(false),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// First failure wins. Kills the plugin and fails every pending request.
    fn fail(&self, err: PluginError) -> PluginError {
        self.fail_as(err, false)
    }

    /// `fail` with `err`, whose reason quotes the plugin's output when `quotes_output` is set.
    fn fail_as(&self, err: PluginError, quotes_output: bool) -> PluginError {
        // For a plugin that receives variables the end is recorded withheld, so no waiting
        // caller, no `failure` and no shutdown report holds what the plugin wrote. A reason
        // that quotes its output becomes the marker under the plugin's name.
        let err = match err {
            PluginError::ProtocolViolation(_) if quotes_output && self.stderr_withheld => {
                PluginError::ProtocolViolation(Refusal::new(messages::named(
                    &self.name,
                    &messages::plugin_text_withheld(),
                )))
            }
            other if self.stderr_withheld => other.withheld(),
            other => other,
        };
        let first = {
            let mut dead = lock(&self.dead);
            dead.get_or_insert_with(|| Ended {
                error: err,
                quotes_output,
            })
            .error
            .clone()
        };
        self.group.kill();
        lock(&self.frames).take();
        let drained: Vec<Arc<Call>> = lock(&self.pending).drain().map(|(_, c)| c).collect();
        for call in drained {
            call.deliver(Err(first.clone()));
        }
        first
    }

    /// The protocol violation that ended the plugin, for the shutdown report. A refusal of the
    /// plugin's own output is named without its reason, which can quote the document; the
    /// host's own reasons, such as a crossed cap, are shown. For a plugin that receives
    /// variables the recorded reason is already the registered marker.
    fn ended_by_violation(&self) -> Option<String> {
        match lock(&self.dead).as_ref()? {
            Ended {
                error: PluginError::ProtocolViolation(r),
                quotes_output,
            } if !quotes_output || self.stderr_withheld => Some(r.reason.clone()),
            Ended {
                error: PluginError::ProtocolViolation(_),
                ..
            } => Some(messages::named(
                &self.name,
                HostPhrase::OutputWithheld.as_static(),
            )),
            _ => None,
        }
    }

    /// Keep `bytes` of standard error in the ring for the exit message. For a plugin that
    /// receives variables only the fact that it wrote something is kept.
    fn keep_stderr(&self, bytes: &[u8]) {
        if self.stderr_withheld {
            self.stderr_seen.store(true, Ordering::Relaxed);
            return;
        }
        let mut ring = lock(&self.stderr);
        ring.extend(bytes);
        let excess = ring.len().saturating_sub(STDERR_RING);
        ring.drain(..excess);
    }

    fn stderr_tail(&self) -> String {
        if self.stderr_withheld {
            return if self.stderr_seen.load(Ordering::Relaxed) {
                messages::stderr_withheld()
            } else {
                String::new()
            };
        }
        let ring = lock(&self.stderr);
        let bytes: Vec<u8> = ring.iter().copied().collect();
        let start = bytes.len().saturating_sub(STDERR_SHOWN);
        let text = String::from_utf8_lossy(&bytes[start..]);
        let text = text.trim_end();
        if text.is_empty() {
            String::new()
        } else {
            messages::stderr_tail(text)
        }
    }

    /// During shutdown the stream or process ending is expected: fail what is
    /// still waiting, but leave success and the kill to `Plugin::shutdown`.
    fn release_pending(&self) {
        let ended = PluginError::Usage(HostPhrase::ShutDown.as_static().into());
        let drained: Vec<Arc<Call>> = {
            let mut pending = lock(&self.pending);
            // Latched under the registration lock: a request that registers later fails
            // with the same end, so the end is never lost.
            let mut latch = lock(&self.released);
            if latch.is_none() {
                *latch = Some(ended.clone());
            }
            drop(latch);
            pending.drain().map(|(_, c)| c).collect()
        };
        for call in drained {
            call.deliver(Err(ended.clone()));
        }
        if let Some(hook) = &self.release_hook {
            (hook.0)();
        }
    }

    /// Collect the exit status and stderr tail, fail every pending request.
    fn tear_down_after_exit(&self) {
        let _ = self.stderr_done.recv_timeout(Duration::from_millis(500));
        let mut status = self
            .group
            .status()
            .unwrap_or_else(|| HostPhrase::StatusUnknown.as_static().into());
        if let Some(limit) = self
            .group
            .exit_status()
            .and_then(|s| limit_hit(s, &self.caps))
        {
            status = messages::status_with_limit(&status, &limit);
        }
        self.fail(PluginError::Exited {
            plugin: self.name.clone(),
            status,
            stderr: self.stderr_tail(),
        });
    }

    /// Standard output ended or broke.
    fn on_stream_end(&self) {
        if self.shutting_down.load(Ordering::SeqCst) {
            self.release_pending();
            return;
        }
        // Let the waiter reap the leader first, so the error carries its
        // status. A leader that is still running gets the exit timer to leave
        // on its own: on Linux the launcher outlives the plugin's output by
        // the time it takes to clear what the plugin left behind.
        if !self.group.wait_done(self.exit_timeout) {
            self.group.kill();
            let _ = self.group.wait_done(self.exit_timeout);
        }
        self.tear_down_after_exit();
    }

    /// The waiter reaped the child. Independent of pipe end of stream.
    fn on_process_exit(&self) {
        if self.shutting_down.load(Ordering::SeqCst) {
            self.release_pending();
            return;
        }
        self.tear_down_after_exit();
    }

    /// A write to standard input failed: the plugin closed it, or the pipe broke. Outside
    /// shutdown that ends the connection as the end of standard output does, kill included,
    /// and an end already recorded stays. During shutdown `Plugin::shutdown` owns the end.
    fn on_write_failed(&self) {
        if !self.shutting_down.load(Ordering::SeqCst) {
            self.on_stream_end();
        }
    }

    /// A frame has started, stopped short and stayed silent for `limit`,
    /// with no request in flight (plugin-protocol.md section 6.3). Inside a
    /// request the request's deadline covers the silence.
    fn stalled(&self, limit: Duration) -> bool {
        if self.shutting_down.load(Ordering::SeqCst) || !lock(&self.pending).is_empty() {
            return false;
        }
        let s = &self.stream;
        let partial = s.read.load(Ordering::SeqCst) > s.framed.load(Ordering::SeqCst);
        s.reading.load(Ordering::SeqCst) && partial && lock(&s.last).elapsed() >= limit
    }

    fn violation(&self, msg: impl Into<String>) {
        self.violation_at(Refusal::new(msg), false);
    }

    /// `violation` for a refusal that keeps the pointer to the refused value. `quotes_output`
    /// marks a refusal of the plugin's own frame or message, whose reason can quote it.
    fn violation_at(&self, refusal: Refusal, quotes_output: bool) {
        self.fail_as(
            PluginError::ProtocolViolation(Refusal {
                reason: messages::named(&self.name, &refusal.reason),
                pointer: refusal.pointer,
            }),
            quotes_output,
        );
    }

    /// The refusal of the plugin's own frame or message: its reason can quote the output.
    fn malformed(&self, refusal: impl Into<Refusal>) {
        self.violation_at(refusal.into(), true);
    }

    /// Route one message, whose envelope passed its checks. `Ok(true)` means a pending request
    /// got its reply; an error is a cap that the message crossed.
    fn dispatch(&self, envelope: Envelope, unsolicited: &mut u32) -> Result<bool, Refusal> {
        let unmatched = |n: &mut u32| {
            *n += 1;
            // Counts even when the message also crosses the plugin's own cap.
            let charged = self.budget.charge_unsolicited();
            if *n > self.caps.unsolicited_messages {
                Err(HostText::UnsolicitedCap {
                    limit: self.caps.unsolicited_messages,
                }
                .to_string())
            } else {
                charged.map(|()| false)
            }
            .map_err(Refusal::new)
        };
        let (id, reply) = match envelope {
            Envelope::Unsolicited => return unmatched(unsolicited),
            Envelope::Reply { id, reply } => (id, reply),
        };
        // The entry stays until its caller returns, so a second reply to the id finds the
        // first recorded (section 6.1).
        let delivered = lock(&self.pending).get(&id).map(|call| call.deliver(reply));
        match delivered {
            Some(true) => {
                // After the record: a test that sees the id knows the reply waits for the
                // caller.
                #[cfg(any(test, feature = "test-support"))]
                if let Some(hook) = &self.reply_hook {
                    (hook.0)(id);
                }
                Ok(true)
            }
            Some(false) => {
                // The id only: a reply's payload can carry document text.
                tracing::debug!(
                    plugin = %self.name,
                    id,
                    "{}",
                    HostPhrase::ReplyDuplicate.as_static()
                );
                unmatched(unsolicited)
            }
            None => {
                tracing::debug!(
                    plugin = %self.name,
                    id,
                    "{}",
                    HostPhrase::ReplyUnmatched.as_static()
                );
                unmatched(unsolicited)
            }
        }
    }
}

/// What an incoming message is, once its envelope passed the checks.
#[derive(Debug)]
pub(crate) enum Envelope {
    /// A notification, a request or a reply with a null id. v1 has no plugin-to-host
    /// requests, so the host counts these and drops them.
    Unsolicited,
    /// A reply that carries a request id.
    Reply {
        /// The request id it answers.
        id: u64,
        /// The result, or the error the plugin sent.
        reply: Reply,
    },
}

/// Check the JSON-RPC envelope of one message the plugin sent (plugin-protocol.md section 2).
///
/// # Errors
/// The reason the message breaks the protocol.
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn check_envelope(msg: &Value) -> Result<Envelope, Refusal> {
    read_envelope(msg, &Overflow::default())
}

/// `check_envelope` for a message whose out-of-range numbers sit at `overflow`. One in the
/// id breaks the envelope; one in the error object fails that reply; one in the result goes
/// with it to the typed reader.
fn read_envelope(msg: &Value, overflow: &Overflow) -> Result<Envelope, Refusal> {
    let envelope = slopvac_plugin::read_envelope(msg, overflow)
        .map_err(|e| Refusal::new(envelope_text(e)).at(e.pointer(msg)))?;
    let slopvac_plugin::Envelope::Reply { id, body } = envelope else {
        return Ok(Envelope::Unsolicited);
    };
    let reply = match body {
        slopvac_plugin::ReplyBody::Error(e) => Err(
            match checked(e, &overflow.under("/error"), parse_error_object) {
                Ok(rpc) => PluginError::Rpc(rpc),
                Err(e) => e.under("/error"),
            },
        ),
        slopvac_plugin::ReplyBody::Result(r) => Ok(Wire {
            value: r.clone(),
            overflow: overflow.under("/result"),
        }),
        _ => return Err(Refusal::new(HostPhrase::ResultOrError.as_static())),
    };
    Ok(Envelope::Reply { id, reply })
}

/// The host's text for a broken envelope rule that the core names.
fn envelope_text(e: slopvac_plugin::EnvelopeError) -> String {
    use slopvac_plugin::EnvelopeError as E;
    let phrase = match e {
        E::NotObject => HostPhrase::NotObject,
        E::BadJsonrpc => HostPhrase::BadJsonrpc,
        E::BadId => HostPhrase::BadId,
        E::NoMethodOrId => HostPhrase::NoMethodOrId,
        E::ResultOrError => HostPhrase::ResultOrError,
        other => return other.to_string(),
    };
    phrase.as_static().to_owned()
}

/// Fuzzing seam: run [`check_envelope`] on `msg` and keep only whether it passed.
///
/// `check_envelope` is crate-private and no public parser reaches it, so the `plugin_frame`
/// target in `fuzz/` calls this export. Only the `fuzzing` feature compiles it.
///
/// # Errors
/// The reason the message breaks the protocol.
#[doc(hidden)]
#[cfg(feature = "fuzzing")]
pub fn check_envelope_for_fuzzing(msg: &Value) -> Result<(), String> {
    check_envelope(msg).map(drop).map_err(|r| r.reason)
}

/// Counts every byte read from the stream, charges it to the whole-run
/// budget and notes when the last arrived.
struct Counted<'a, R> {
    inner: R,
    read: u64,
    seen: &'a Activity,
    budget: Arc<RunBudget>,
    /// Set when a read broke the whole-run budget.
    breach: Option<String>,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.seen.reading.store(true, Ordering::SeqCst);
        let got = self.inner.read(buf);
        self.seen.reading.store(false, Ordering::SeqCst);
        let n = got?;
        if n > 0 {
            self.read = self.read.saturating_add(n as u64);
            *lock(&self.seen.last) = Instant::now();
            self.seen.read.store(self.read, Ordering::SeqCst);
        }
        // Charged as bytes leave the pipe: partial frames, read-ahead and
        // failed streams count too.
        if let Err(m) = self.budget.charge_stdout(n as u64) {
            self.breach = Some(m);
            return Err(io::Error::other(HostPhrase::BudgetExceeded.as_static()));
        }
        Ok(n)
    }
}

/// Read and route frames until the stream ends or breaks.
///
/// The first reply is the `initialize` reply. After it the reader stops until
/// `limits_ready` fires, so the next frame meets the negotiated body limit
/// rather than the pre-initialize one (plugin-protocol.md section 2.2). A
/// closed `limits_ready` means the handshake failed and the reader stops.
///
/// The volume cap counts every byte the frames consumed, headers and bodies.
fn reader_loop(shared: &Shared, stdout: impl Read, limits_ready: &Receiver<()>) {
    let mut r = BufReader::new(Counted {
        inner: stdout,
        read: 0,
        seen: &shared.stream,
        budget: Arc::clone(&shared.budget),
        breach: None,
    });
    let mut unsolicited = 0u32;
    let mut negotiated = false;
    loop {
        let frame = read_frame_with(&mut r, &|| shared.max_body.load(Ordering::SeqCst));
        if let Some(m) = r.get_mut().breach.take() {
            return shared.violation(m);
        }
        match frame {
            Ok(None) | Err(FrameError::Io(_)) => return shared.on_stream_end(),
            Err(FrameError::Framing(m)) => return shared.malformed(m),
            Ok(Some(body)) => {
                // Bytes buffered for the next frame are not consumed yet.
                let total = r.get_ref().read - r.buffer().len() as u64;
                shared.stream.framed.store(total, Ordering::SeqCst);
                if total > shared.caps.stdout_bytes {
                    return shared.violation(HostPhrase::StdoutCap.as_static());
                }
                match route(shared, &body, &mut unsolicited) {
                    None => return,
                    Some(true) if !negotiated => {
                        if limits_ready.recv().is_err() {
                            return;
                        }
                        negotiated = true;
                    }
                    Some(_) => {}
                }
            }
        }
    }
}

/// Parse and route one frame `body`. `Some(true)` means a pending request got its reply; `None`
/// means the body ended the plugin: a malformed body, or a message past a cap.
fn route(shared: &Shared, body: &[u8], unsolicited: &mut u32) -> Option<bool> {
    let envelope = strict::parse_wire(body)
        .and_then(|(msg, overflow)| read_envelope(&msg, &overflow))
        .map_err(|m| shared.malformed(m))
        .ok()?;
    shared
        .dispatch(envelope, unsolicited)
        .map_err(|m| shared.violation_at(m, false))
        .ok()
}

/// Splits stderr into lines for the debug log (plugin-protocol.md section 7).
/// A line longer than [`STDERR_LOG_LINE`] is cut there. A plugin that receives variables gets
/// its lines logged by length only, and their bytes are never kept.
struct LogLines {
    line: Vec<u8>,
    /// Bytes of the current line, up to the cut, without a trailing `\r`.
    len: usize,
    /// The last byte counted was a `\r`.
    cr: bool,
    cut: bool,
    mode: StderrLog,
    /// The plugin receives variables, so no line text is kept (config.md, section 1.3.1).
    withheld: bool,
}

impl LogLines {
    fn new(mode: StderrLog, withheld: bool) -> Self {
        Self {
            line: Vec::new(),
            len: 0,
            cr: false,
            cut: false,
            mode,
            withheld,
        }
    }

    fn keeps_text(&self) -> bool {
        self.mode == StderrLog::Lines && !self.withheld
    }

    fn feed(&mut self, plugin: &str, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                self.emit(plugin);
            } else if self.len + usize::from(self.cr) < STDERR_LOG_LINE {
                self.len += usize::from(self.cr);
                self.cr = b == b'\r';
                self.len += usize::from(!self.cr);
                if self.keeps_text() {
                    self.line.push(b);
                }
            } else {
                self.cut = true;
            }
        }
    }

    fn pending(&self) -> bool {
        self.len > 0 || self.cr || self.cut
    }

    fn emit(&mut self, plugin: &str) {
        if self.keeps_text() {
            let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
            let text = slopvac_sanitize::line(&String::from_utf8_lossy(line));
            let cut = if self.cut { " [cut]" } else { "" };
            tracing::debug!(target: STDERR_LOG_TARGET, plugin, "{text}{cut}");
        } else {
            let why = if self.withheld {
                HostPhrase::StderrLineWithheldEnv
            } else {
                HostPhrase::StderrLineWithheld
            };
            tracing::debug!(
                target: STDERR_LOG_TARGET,
                plugin,
                bytes = self.len,
                cut = self.cut,
                "{}",
                why.as_static()
            );
        }
        self.line.clear();
        self.len = 0;
        self.cr = false;
        self.cut = false;
    }
}

fn stderr_loop(shared: &Shared, mut stderr: impl Read, done: Sender<()>) {
    let mut buf = [0u8; 8192];
    let mut total: u64 = 0;
    let mut log = LogLines::new(shared.stderr_log, shared.stderr_withheld);
    loop {
        match stderr.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                total = total.saturating_add(n as u64);
                if tracing::enabled!(target: STDERR_LOG_TARGET, tracing::Level::DEBUG) {
                    log.feed(&shared.name, &buf[..n]);
                }
                shared.keep_stderr(&buf[..n]);
                if let Some(hook) = &shared.stderr_read_hook {
                    (hook.0)(total);
                }
                if let Err(m) = shared.budget.charge_stderr(n as u64) {
                    shared.violation(m);
                    break;
                }
                if total > shared.caps.stderr_bytes {
                    shared.violation(HostPhrase::StderrCap.as_static());
                    break;
                }
            }
        }
    }
    if log.pending() {
        log.emit(&shared.name);
    }
    drop(done);
}

/// A running connection with no hook semantics yet.
struct Conn {
    shared: Arc<Shared>,
    ids: IdAllocator,
    cancel_grace: Duration,
    /// Releases the reader once the negotiated limits are installed.
    limits_ready: Option<Sender<()>>,
    /// Dropping this stops the lifetime watchdog.
    _watchdog_stop: Sender<()>,
}

/// One request's ordering point (plugin-protocol.md sections 6.2 and 6.3). The reader records
/// the reply, the writer the end of a binary frame's write, and `cancel_pending` the cancel,
/// each under the one lock in `events`, so the order in which they took that lock is the order
/// in which they happened. The condition variable only wakes the caller, which then decides
/// from what is recorded ([`decide`]), never from which event woke it.
struct Call {
    events: Mutex<Events>,
    changed: Condvar,
}

/// What has happened to a request so far.
#[derive(Debug)]
struct Events {
    /// The reply and the moment the reader recorded it. The caller takes it when it decides.
    reply: Option<(Instant, Reply)>,
    /// A reply was recorded; a second reply to the same id is dropped (section 6.1).
    replied: bool,
    /// The write of the request's frame.
    write: WriteState,
    /// What was already recorded when the cancel came, if one did.
    cancel: Option<Seen>,
}

/// The write of a request's frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteState {
    /// A frame with no reservation: its caller does not wait for the write.
    Untracked,
    /// The writer has not finished the frame.
    Pending,
    /// The writer finished the frame at this moment.
    Done(Instant),
    /// The frame went unwritten: the connection ended.
    Failed,
}

/// What a cancel found recorded when it reached the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    /// The write had ended, or is not watched.
    written: bool,
    /// The reply had arrived.
    replied: bool,
}

/// How the write of a binary frame fails its call (section 6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unwritten {
    /// Not written before the cancel or by the deadline: the plugin is killed as a timeout.
    Missed,
    /// The write failed, so the connection is closed.
    Failed,
}

/// The caller's decision from a request's events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// The reply stands: it came in time and before any cancel, and so did the write.
    Stands,
    /// The reply came after the deadline: a timeout (section 6.2). A write still unfinished at
    /// the deadline kills the plugin too.
    Late(Option<Unwritten>),
    /// The cancel came before a reply in time: the reply is discarded, and no second answer
    /// is awaited.
    Discarded,
    /// The write fails the call.
    Unwritten(Unwritten),
    /// A cancel with the write done and no reply: `$/cancelRequest` and the cancel grace.
    Cancel,
    /// The deadline passed with no reply and the write done.
    Deadline,
}

impl Events {
    /// How the write fails a call with `deadline`, once the write has ended or the deadline
    /// has passed: a write still unfinished then, or finished after the deadline, is missed.
    fn unwritten_by(&self, deadline: Instant) -> Option<Unwritten> {
        match self.write {
            WriteState::Untracked => None,
            WriteState::Done(at) => (at > deadline).then_some(Unwritten::Missed),
            WriteState::Pending => Some(Unwritten::Missed),
            WriteState::Failed => Some(Unwritten::Failed),
        }
    }
}

/// The decision table over a request's events at `now`, or `None` while the caller waits:
///
/// 1. A reply after the deadline is a timeout, whatever else happened (section 6.2).
/// 2. A cancel that came before the write ended kills the plugin now, with no cancel grace,
///    as a timeout: a cancel frame would only queue behind the blocked write.
/// 3. A cancel that came after the write and before a reply in time discards that reply.
/// 4. A reply in time and the write, both before any cancel, stand.
/// 5. A cancel after the write, with no reply, gets the cancel grace.
/// 6. The deadline with no reply ends the wait.
///
/// From row 3 on, a write that failed, finished after the deadline or is still unfinished at
/// the deadline fails the call (section 6.3).
fn decide(ev: &Events, deadline: Instant, now: Instant) -> Option<Verdict> {
    let replied = ev.reply.as_ref().map(|(at, _)| *at);
    if replied.is_some_and(|at| at > deadline) {
        return Some(Verdict::Late(ev.unwritten_by(deadline)));
    }
    if ev.cancel.is_some_and(|seen| !seen.written) {
        return Some(Verdict::Unwritten(Unwritten::Missed));
    }
    let ended = ev.write != WriteState::Pending;
    if (ended || now >= deadline)
        && let Some(how) = ev.unwritten_by(deadline)
    {
        return Some(Verdict::Unwritten(how));
    }
    match (ev.cancel, replied) {
        (Some(seen), _) if seen.replied => Some(Verdict::Stands),
        (Some(_), Some(_)) => Some(Verdict::Discarded),
        (Some(_), None) => Some(Verdict::Cancel),
        (None, Some(_)) if ended => Some(Verdict::Stands),
        (None, None) if now >= deadline => Some(Verdict::Deadline),
        (None, _) => None,
    }
}

impl Call {
    fn new(write: WriteState) -> Arc<Self> {
        Arc::new(Self {
            events: Mutex::new(Events {
                reply: None,
                replied: false,
                write,
                cancel: None,
            }),
            changed: Condvar::new(),
        })
    }

    /// Record an event under the lock, then wake the caller.
    fn record<T>(&self, event: impl FnOnce(&mut Events) -> T) -> T {
        let got = event(&mut lock(&self.events));
        self.changed.notify_all();
        got
    }

    /// Record the reply, stamped now. `false` when a reply was already recorded.
    fn deliver(&self, reply: Reply) -> bool {
        self.record(|ev| {
            let first = !ev.replied;
            if first {
                ev.replied = true;
                ev.reply = Some((Instant::now(), reply));
            }
            first
        })
    }

    /// Record the cancel with what it finds recorded. A second cancel changes nothing.
    fn cancel(&self) {
        self.record(|ev| {
            if ev.cancel.is_none() {
                ev.cancel = Some(Seen {
                    written: ev.write != WriteState::Pending,
                    replied: ev.replied,
                });
            }
        });
    }

    /// Record the end of the frame's write, stamped now: written, or gone unwritten.
    fn wrote(&self, written: bool) {
        self.record(|ev| {
            if ev.write == WriteState::Pending {
                ev.write = if written {
                    WriteState::Done(Instant::now())
                } else {
                    WriteState::Failed
                };
            }
        });
    }

    /// Wait until the events decide the call with `deadline`, then take the reply, if any.
    /// `in_time` runs once, outside the lock, when a reply in time waits for its write.
    fn decided(&self, deadline: Instant, in_time: impl Fn()) -> (Verdict, Option<Reply>) {
        let mut told = false;
        let mut ev = lock(&self.events);
        loop {
            let now = Instant::now();
            if let Some(verdict) = decide(&ev, deadline, now) {
                return (verdict, ev.reply.take().map(|(_, r)| r));
            }
            if ev.reply.is_some() && !told {
                told = true;
                drop(ev);
                in_time();
                ev = lock(&self.events);
                continue;
            }
            // std has no absolute-deadline Condvar wait, so a thread preempted between this
            // computation and the park can wake up to one scheduling quantum late.
            let wait = deadline.saturating_duration_since(now);
            ev = self
                .changed
                .wait_timeout(ev, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Wait up to `grace` for the reply and take it, with the moment the reader recorded it.
    fn reply_within(&self, grace: Duration) -> Option<(Instant, Reply)> {
        let (mut ev, _) = self
            .changed
            .wait_timeout_while(lock(&self.events), grace, |ev| ev.reply.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        ev.reply.take()
    }
}

impl Conn {
    fn dead(&self) -> Option<PluginError> {
        lock(&self.shared.dead).as_ref().map(|e| e.error.clone())
    }

    /// Encode `msg`, capped at the negotiated limit, and queue it for the writer.
    fn send_frame<T: Serialize>(&self, msg: &T, deadline: Instant) -> Result<(), PluginError> {
        let body = self.encode_body(msg)?;
        self.send_body(Outgoing::new(body), deadline)
    }

    /// Serialize `msg` into a buffer that stops at the negotiated limit (section 5.5.6).
    fn encode_body<T: Serialize>(&self, msg: &T) -> Result<Vec<u8>, PluginError> {
        let max = self.shared.max_body.load(Ordering::SeqCst);
        encode_capped(msg, max, 0)
    }

    /// Queue one frame for the writer, only when its body as serialized fits the negotiated
    /// limit: the final gate of section 5.5.6.
    fn send_body(&self, frame: Outgoing, deadline: Instant) -> Result<(), PluginError> {
        let max = self.shared.max_body.load(Ordering::SeqCst);
        if frame.body.len() > max {
            return Err(PluginError::MessageTooLarge(
                HostText::BytesExceed {
                    bytes: frame.body.len(),
                    max,
                }
                .to_string(),
            ));
        }
        let Some(tx) = lock(&self.shared.frames).clone() else {
            return Err(self
                .dead()
                .unwrap_or_else(|| PluginError::Usage(HostPhrase::Closed.as_static().into())));
        };
        match tx.send_deadline(frame, deadline) {
            Ok(()) => Ok(()),
            Err(crossbeam_channel::SendTimeoutError::Timeout(_)) => Err(self
                .shared
                .fail(self.timeout(HostPhrase::WriteBlocked.as_static()))),
            Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => Err(self
                .dead()
                .unwrap_or_else(|| PluginError::Usage(HostPhrase::Closed.as_static().into()))),
        }
    }

    fn timeout(&self, what: &str) -> PluginError {
        PluginError::Timeout {
            plugin: self.shared.name.clone(),
            what: what.to_owned(),
        }
    }

    fn notify<P: Serialize>(
        &self,
        method: &str,
        params: Option<&P>,
        timeout: Duration,
    ) -> Result<(), PluginError> {
        let msg = Notification::new(method, params);
        self.send_frame(&msg, Instant::now() + timeout)
    }

    /// Send a request and wait for its reply.
    ///
    /// With `escalate`, a missed deadline cancels the request and then kills the
    /// plugin when it stays silent. Without it, the caller just gives up.
    fn request<P: Serialize>(
        &self,
        method: &str,
        params: Option<&P>,
        timeout: Duration,
        escalate: bool,
    ) -> Reply {
        let id = self.allocate_id()?;
        let deadline = Instant::now() + timeout;
        self.send_request(id, method, deadline, escalate, None, || {
            let body = self.encode_body(&Request::new(id, method, params))?;
            Ok(Outgoing::new(body))
        })
    }

    /// The next request id. Running out is a fatal host error (section 6.1).
    fn allocate_id(&self) -> Result<RequestId, PluginError> {
        self.ids
            .next_id()
            .and_then(|n| RequestId::new(n).ok_or(PluginError::RequestIdExhausted))
            .map_err(|e| self.shared.fail(e))
    }

    /// Register request `id`, send the frame that `build` makes for it, and wait until its
    /// [`Call`] decides by `deadline`. With a `receipt`, the reply counts only once the frame
    /// is written by the same deadline: a missed write tears the connection down (section
    /// 6.3). The request stays registered until the call returns, so `cancel_pending` reaches
    /// it while it waits for the write too.
    fn send_request(
        &self,
        id: RequestId,
        method: &str,
        deadline: Instant,
        escalate: bool,
        receipt: Option<WriteReceipt>,
        build: impl FnOnce() -> Result<Outgoing, PluginError>,
    ) -> Reply {
        let call = receipt
            .as_ref()
            .map_or_else(|| Call::new(WriteState::Untracked), |r| Arc::clone(&r.call));
        {
            let mut pending = lock(&self.shared.pending);
            if let Some(e) = self.dead() {
                return Err(e);
            }
            if let Some(e) = lock(&self.shared.released).clone() {
                return Err(e);
            }
            // A breach of the whole-run budget by any plugin of the run ends this one too, so no
            // request reaches a live plugin after it (threat model P3).
            if let Some(m) = self.shared.budget.breach() {
                drop(pending);
                return Err(self.shared.fail(PluginError::ProtocolViolation(
                    messages::named(&self.shared.name, &m).into(),
                )));
            }
            pending.insert(id.get(), Arc::clone(&call));
        }
        let _registered = Registration {
            pending: &self.shared.pending,
            id: id.get(),
        };
        build().and_then(|frame| self.send_body(frame, deadline))?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(hook) = &self.shared.wait_hook {
            (hook.0)(id.get());
        }
        let (verdict, reply) = call.decided(deadline, || {
            #[cfg(any(test, feature = "test-support"))]
            if let Some(hook) = &self.shared.in_time_hook {
                (hook.0)(id.get());
            }
        });
        let answer = || reply.unwrap_or_else(|| Err(self.dead().unwrap_or(PluginError::Cancelled)));
        let result = match verdict {
            Verdict::Stands => answer(),
            // The plugin answered, so there is nothing to cancel; the deadline still stands.
            Verdict::Late(unwritten) => {
                let late = self.settle(answer(), true, method);
                if let Some(how) = unwritten {
                    // The kill is what counts here; the late answer's error is the result.
                    let _ = self.write_failure(how);
                }
                Err(late)
            }
            Verdict::Discarded => Err(self.settle(answer(), false, method)),
            // A write still blocked at the cancel or the deadline ends with a kill now: a cancel
            // frame would only queue behind it, and the cancel grace would keep the connection
            // and the reservation past the hook timer.
            Verdict::Unwritten(how) => Err(self.write_failure(how)),
            Verdict::Cancel => self.cancel_and_wait(id, &call, deadline, false, method),
            Verdict::Deadline if escalate => {
                self.cancel_and_wait(id, &call, deadline, true, method)
            }
            Verdict::Deadline => Err(self.timeout(
                &HostText::MethodNoReply {
                    method: method.to_owned(),
                }
                .to_string(),
            )),
        };
        // The reservation goes back with the call, if the writer has not given it back.
        drop(receipt);
        result
    }

    /// The error for a binary frame whose write fails its call: a missed write kills the
    /// plugin as a timeout, and a failed one leaves the closed connection's error.
    fn write_failure(&self, how: Unwritten) -> PluginError {
        match how {
            Unwritten::Missed => self
                .shared
                .fail(self.timeout(HostPhrase::WriteBlocked.as_static())),
            Unwritten::Failed => self
                .dead()
                .unwrap_or_else(|| PluginError::Usage(HostPhrase::Closed.as_static().into())),
        }
    }

    /// Send `$/cancelRequest`, then give the plugin the grace period to answer. An answer
    /// recorded after `deadline` is a timeout, however the wait began (section 6.2).
    fn cancel_and_wait(
        &self,
        id: RequestId,
        call: &Call,
        deadline: Instant,
        deadline_passed: bool,
        method: &str,
    ) -> Reply {
        let _ = self.notify(
            method::CANCEL_REQUEST,
            Some(&CancelParams { id }),
            self.cancel_grace,
        );
        let Some((at, answer)) = call.reply_within(self.cancel_grace) else {
            let err = self.timeout(
                &HostText::MethodIgnoredCancel {
                    method: method.to_owned(),
                }
                .to_string(),
            );
            return Err(self.shared.fail(err));
        };
        Err(self.settle(answer, deadline_passed || at > deadline, method))
    }

    /// The error for an answer the host discards (plugin-protocol.md section 6.2).
    fn settle(&self, answer: Reply, deadline_passed: bool, method: &str) -> PluginError {
        match answer {
            Err(e) if !matches!(e, PluginError::Rpc(_)) => e,
            _ if deadline_passed => self.timeout(
                &HostText::MethodPassedDeadline {
                    method: method.to_owned(),
                }
                .to_string(),
            ),
            _ => PluginError::Cancelled,
        }
    }

    fn cancel_all(&self) {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(hook) = &self.shared.cancel_hook {
            hook.call();
        }
        for call in lock(&self.shared.pending).values() {
            call.cancel();
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        // The drop guard of plugin-protocol.md section 3: nothing outlives the host.
        if !self.shared.shutting_down.load(Ordering::SeqCst) {
            self.shared
                .fail(PluginError::Usage(HostPhrase::Dropped.as_static().into()));
        }
        // Blocks while another kill is in flight; does nothing once reaped.
        self.shared.group.kill();
        // The waiter reaps the leader and unregisters the group.
        let _ = self.shared.group.wait_done(self.shared.cleanup_wait);
    }
}

/// Limits and capabilities fixed by `initialize`.
#[derive(Debug, Clone)]
pub struct Negotiated {
    /// Body limit, both directions.
    pub max_message_bytes: usize,
    /// Documents per request.
    pub max_batch_documents: usize,
    /// Requests in flight.
    pub max_in_flight: usize,
    /// Hooks the plugin offers, known kinds only.
    pub hooks: Vec<HookDecl>,
    /// Whether `document-path` was granted.
    pub document_path: bool,
    /// Plugin name and version as reported. For a plugin that receives environment variables
    /// both are the withholding marker: the reply is unchecked text that can quote a value
    /// (config.md, section 1.3.1).
    pub info: NameVersion,
}

/// A started, initialised plugin.
pub struct Plugin {
    conn: Conn,
    negotiated: Negotiated,
    inflight_tx: Sender<()>,
    inflight_rx: Receiver<()>,
    timeouts: Timeouts,
    pub(crate) binary_budget: Arc<InFlightBudget>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) binary_reserved_hook: Option<DrainHook>,
}

impl std::fmt::Debug for Plugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plugin")
            .field("name", &self.conn.shared.name)
            .field("negotiated", &self.negotiated)
            .finish_non_exhaustive()
    }
}

/// `e`, with [`PluginError::withheld`] applied when `withhold` is set.
fn screen(withhold: bool, e: PluginError) -> PluginError {
    if withhold { e.withheld() } else { e }
}

fn prespawn(
    spec: &PluginSpec,
    cfg: &HostConfig,
    gate: &dyn SpawnGate,
) -> Result<Launch, PluginError> {
    let launch = gate.check(spec)?;
    if spec.declaration.network && cfg.offline {
        return Err(PluginError::Offline(spec.name.clone()));
    }
    for f in &spec.declaration.features.required {
        if !cfg.features.contains(f) {
            return Err(PluginError::RequiredFeatureMissing(f.clone()));
        }
    }
    Ok(launch)
}

/// The hooks of the reply that the host knows and calls. Every hook of a known kind is checked
/// against the manifest (section 4.3), whether or not the host calls that kind in this run; only
/// then are the kinds the host does not call dropped. A hook of an unknown kind is ignored. The
/// error is the detail of a `plugin-declaration-mismatch`.
fn offered_hooks(
    reply: &[HookDecl],
    cfg: &HostConfig,
    decl: &PluginDeclaration,
) -> Result<Vec<HookDecl>, String> {
    // The declarations by (kind, id), built once: `within` still decides the format subset.
    let mut declared: HashMap<(&str, &str), Vec<&HookDecl>> = HashMap::new();
    for d in &decl.hooks {
        declared.entry((&d.kind, &d.id)).or_default().push(d);
    }
    let mut hooks = Vec::new();
    for h in reply {
        let Some(kind) = HookKind::parse(&h.kind) else {
            continue;
        };
        let allowed = declared
            .get(&(h.kind.as_str(), h.id.as_str()))
            .is_some_and(|ds| ds.iter().any(|d| h.within(d)));
        if !allowed {
            return Err(HostText::HookNotInManifest {
                kind: h.kind.clone(),
                id: h.id.clone(),
            }
            .to_string());
        }
        if !cfg.hook_kinds.contains(&kind) {
            continue;
        }
        let mut offered = h.clone();
        // Only a binary extractor defines `formats`; on any other kind the key is unknown.
        if kind != HookKind::BinaryExtractor {
            offered.formats.clear();
        }
        hooks.push(offered);
    }
    Ok(hooks)
}

fn check_reply(
    spec: &PluginSpec,
    cfg: &HostConfig,
    reply: &InitializeResult,
) -> Result<Negotiated, PluginError> {
    let mismatch = |m: String| PluginError::DeclarationMismatch(messages::named(&spec.name, &m));
    let decl = &spec.declaration;
    if !(u64::from(MIN_PROTOCOL_VERSION)..=u64::from(PROTOCOL_VERSION))
        .contains(&reply.protocol_version)
    {
        return Err(PluginError::ProtocolVersionUnsupported {
            host: format!("{MIN_PROTOCOL_VERSION}..={PROTOCOL_VERSION}"),
            plugin: reply.protocol_version.to_string(),
        });
    }
    let caps = &reply.capabilities;
    if caps.requires_network != decl.network {
        return Err(mismatch(
            HostText::NetworkDiffers {
                reply: caps.requires_network.to_string(),
                manifest: decl.network.to_string(),
            }
            .to_string(),
        ));
    }
    for f in &caps.features.required {
        if !cfg.features.contains(f) {
            return Err(PluginError::RequiredFeatureMissing(f.clone()));
        }
        if !decl.features.required.contains(f) {
            return Err(mismatch(
                HostText::FeatureNotRequired { feature: f.clone() }.to_string(),
            ));
        }
    }
    for f in &caps.features.optional {
        if !decl.features.optional.contains(f) {
            return Err(mismatch(
                HostText::FeatureNotOptional { feature: f.clone() }.to_string(),
            ));
        }
    }
    let hooks = offered_hooks(&caps.hooks, cfg, decl).map_err(mismatch)?;
    // A limit out of range names the member in the `initialize` result.
    let out = |m: String, at: &str| {
        PluginError::OutputInvalid(Refusal::new(messages::named(&spec.name, &m)).at(at))
    };
    let l = reply.limits;
    let max_msg = usize::try_from(l.max_message_bytes)
        .ok()
        .filter(|&m| m as u64 >= MIN_MESSAGE_BYTES && m <= cfg.max_message_bytes)
        .ok_or_else(|| {
            out(
                HostText::LimitOutOfRange {
                    field: "maxMessageBytes".to_owned(),
                    value: l.max_message_bytes,
                }
                .to_string(),
                "/limits/maxMessageBytes",
            )
        })?;
    let max_batch = usize::try_from(l.max_batch_documents)
        .ok()
        .filter(|&m| (1..=cfg.max_batch_documents).contains(&m))
        .ok_or_else(|| {
            out(
                HostText::LimitOutOfRange {
                    field: "maxBatchDocuments".to_owned(),
                    value: l.max_batch_documents,
                }
                .to_string(),
                "/limits/maxBatchDocuments",
            )
        })?;
    let max_flight = usize::try_from(l.max_in_flight)
        .ok()
        .filter(|&m| (1..=cfg.max_in_flight).contains(&m))
        .ok_or_else(|| {
            out(
                HostText::LimitOutOfRange {
                    field: "maxInFlight".to_owned(),
                    value: l.max_in_flight,
                }
                .to_string(),
                "/limits/maxInFlight",
            )
        })?;
    let wants_path = |s: &[String]| s.iter().any(|f| f == FEATURE_DOCUMENT_PATH);
    let document_path = cfg.features.iter().any(|f| f == FEATURE_DOCUMENT_PATH)
        && (wants_path(&caps.features.required) || wants_path(&caps.features.optional));
    Ok(Negotiated {
        max_message_bytes: max_msg,
        max_batch_documents: max_batch,
        max_in_flight: max_flight,
        hooks,
        document_path,
        // A granted plugin's identity is kept as the marker, so no `Debug` form of `Plugin` or
        // `Negotiated` carries what it wrote; the limits and hooks are checked above.
        info: if spec.env.is_empty() {
            reply.plugin_info.clone()
        } else {
            NameVersion {
                name: messages::plugin_text_withheld(),
                version: messages::plugin_text_withheld(),
            }
        },
    })
}

impl Plugin {
    /// Check the gate, spawn the plugin and run the `initialize` handshake.
    ///
    /// # Errors
    /// Any pre-spawn refusal, spawn failure or handshake failure. On failure
    /// the process group is already dead, and the error carries what its
    /// teardown left undone.
    pub fn start(
        spec: &PluginSpec,
        cfg: &HostConfig,
        gate: &dyn SpawnGate,
    ) -> Result<Self, StartError> {
        if let Some(m) = cfg.budget.breach() {
            return Err(StartError {
                error: PluginError::ProtocolViolation(messages::named(&spec.name, &m).into()),
                teardown: Teardown::default(),
            });
        }
        let launch = prespawn(spec, cfg, gate).map_err(|error| StartError {
            error,
            teardown: Teardown::default(),
        })?;
        #[cfg(unix)]
        if let Some(error) = interpreter_refusal(spec, &launch, cfg) {
            return Err(StartError {
                error,
                teardown: Teardown::default(),
            });
        }
        // The breach is published under the lock that guards the spawn, so a
        // start that waited in its gate cannot spawn after a breach.
        let conn = cfg
            .budget
            .admit(|| spawn(spec, launch, cfg))
            .map_err(|m| StartError {
                error: PluginError::ProtocolViolation(messages::named(&spec.name, &m).into()),
                teardown: Teardown::default(),
            })??;
        let group = Arc::clone(&conn.shared.group);
        // A failed handshake drops the connection, which kills the group and
        // waits for the reap, so the teardown is final here.
        // Only the handshake reads what the running plugin wrote; the checks before the spawn
        // name what the host and the hashed manifest hold.
        Self::handshake(conn, spec, cfg).map_err(|error| StartError {
            error: screen(!spec.env.is_empty(), error),
            teardown: group.teardown(),
        })
    }

    /// Run `initialize` and `initialized` over a fresh connection.
    fn handshake(mut conn: Conn, spec: &PluginSpec, cfg: &HostConfig) -> Result<Self, PluginError> {
        let params = InitializeParams {
            capabilities: HostCapabilities {
                features: &cfg.features,
                hooks: cfg.hook_kinds.iter().map(|k| k.as_str()).collect(),
            },
            host_info: HostInfo {
                name: &cfg.host_name,
                version: &cfg.host_version,
            },
            limits: HostLimits {
                max_batch_documents: cfg.max_batch_documents,
                max_message_bytes: cfg.max_message_bytes,
            },
            min_protocol_version: MIN_PROTOCOL_VERSION,
            offline: cfg.offline,
            protocol_version: PROTOCOL_VERSION,
        };
        let result = match conn.request(
            method::INITIALIZE,
            Some(&params),
            cfg.timeouts.initialize,
            true,
        ) {
            Ok(v) => v,
            Err(PluginError::Rpc(e)) if e.code_name() == "protocol-version-unsupported" => {
                return Err(PluginError::ProtocolVersionUnsupported {
                    host: format!("{MIN_PROTOCOL_VERSION}..={PROTOCOL_VERSION}"),
                    plugin: e
                        .data
                        .get("supported")
                        .map_or_else(|| HostPhrase::Unknown.as_static().into(), Value::to_string),
                });
            }
            Err(e) => return Err(e),
        };
        if let Some(place) = result
            .overflow
            .first_read_by(&result.value, |v| InitializeResult::deserialize(v))
        {
            return Err(PluginError::OutputInvalid(
                Refusal::new(messages::named(
                    &spec.name,
                    &HostText::InitializeResult {
                        error: StrictPhrase::NonFinite.as_static().to_owned(),
                    }
                    .to_string(),
                ))
                .at(place),
            ));
        }
        let reply: InitializeResult =
            slopvac_plugin::from_value_at(&result.value).map_err(|e| {
                PluginError::OutputInvalid(
                    Refusal::new(messages::named(
                        &spec.name,
                        &HostText::InitializeResult {
                            error: e.error.to_string(),
                        }
                        .to_string(),
                    ))
                    .at(crate::protocol::hook_place(&result.value, e.pointer)),
                )
            })?;
        let negotiated = check_reply(spec, cfg, &reply)?;
        conn.shared
            .max_body
            .store(negotiated.max_message_bytes, Ordering::SeqCst);
        // The reader stopped after the reply; it resumes under the new limit.
        if let Some(ready) = conn.limits_ready.take() {
            if !cfg.limits_pause.is_zero() {
                thread::sleep(cfg.limits_pause);
            }
            let _ = ready.send(());
        }
        conn.notify(
            method::INITIALIZED,
            Some(&InitializedParams {}),
            cfg.timeouts.initialize,
        )?;
        let (inflight_tx, inflight_rx) = bounded(negotiated.max_in_flight);
        // A production build always draws on the host budget (section 5.5.6: one budget of
        // 64 MiB for the host); only a test build can hand a plugin another one.
        #[cfg(any(test, feature = "test-support"))]
        let binary_budget = Arc::clone(&cfg.binary_budget);
        #[cfg(not(any(test, feature = "test-support")))]
        let binary_budget = InFlightBudget::host();
        Ok(Self {
            conn,
            negotiated,
            inflight_tx,
            inflight_rx,
            timeouts: cfg.timeouts,
            binary_budget,
            #[cfg(any(test, feature = "test-support"))]
            binary_reserved_hook: cfg.binary_reserved_hook.clone(),
        })
    }

    /// Limits and capabilities fixed by the handshake.
    #[must_use]
    pub fn negotiated(&self) -> &Negotiated {
        &self.negotiated
    }

    /// The plugin name used in diagnostics.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.conn.shared.name
    }

    /// Whether the plugin offers the hook.
    #[must_use]
    pub fn offers(&self, kind: HookKind, id: &str) -> bool {
        self.negotiated
            .hooks
            .iter()
            .any(|h| h.kind == kind.as_str() && h.id == id)
    }

    /// Send one hook request and return its raw `result`.
    ///
    /// Only hooks the plugin offered are called. At most `maxInFlight`
    /// requests run at once; extra callers wait for a slot inside the deadline.
    /// A `binary-extractor` hook is refused before anything is sent: its request goes
    /// through [`binary_extract`](Self::binary_extract), which sizes and reserves it
    /// (section 5.5.6) and checks the reply.
    ///
    /// # Errors
    /// Any [`PluginError`]. A timeout or protocol failure kills the plugin.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "the public signature takes the value, as it always did"
    )]
    pub fn call(&self, kind: HookKind, id: &str, params: Value) -> Result<Value, PluginError> {
        if kind == HookKind::BinaryExtractor {
            return Err(PluginError::Usage(
                HostText::BinaryRawCall {
                    name: self.name().to_owned(),
                    id: id.to_owned(),
                }
                .to_string(),
            ));
        }
        // A raw reply has no typed reader, so an out-of-range number in it reads as `null`.
        self.call_with(kind, id, &params).map(|wire| wire.value)
    }

    /// [`call`](Self::call) with typed parameters.
    ///
    /// # Errors
    /// Any [`PluginError`]. A timeout or protocol failure kills the plugin.
    pub(crate) fn call_with<P: Serialize>(
        &self,
        kind: HookKind,
        id: &str,
        params: &P,
    ) -> Result<Wire, PluginError> {
        self.require_offered(kind, id)?;
        let deadline = self.hook_deadline(kind);
        let _slot = self.slot(deadline)?;
        self.conn
            .request(
                kind.method(),
                Some(params),
                deadline.saturating_duration_since(Instant::now()),
                true,
            )
            .map_err(|e| self.screen(e))
    }

    /// [`call_with`](Self::call_with) for a request that the caller sized and built itself:
    /// `frame` is request `id`, from [`request_id`](Self::request_id), and `deadline` is the
    /// one the caller took from [`hook_deadline`](Self::hook_deadline) before it started. The
    /// reply counts only once the writer has finished `frame`, which `receipt` reports, by the
    /// same deadline.
    ///
    /// # Errors
    /// Any [`PluginError`]. A timeout or protocol failure kills the plugin.
    pub(crate) fn call_frame(
        &self,
        kind: HookKind,
        hook: &str,
        id: RequestId,
        (frame, receipt): (Outgoing, WriteReceipt),
        deadline: Instant,
    ) -> Result<Wire, PluginError> {
        self.require_offered(kind, hook)?;
        let _slot = self.slot(deadline)?;
        self.conn
            .send_request(id, kind.method(), deadline, true, Some(receipt), || {
                Ok(frame)
            })
            .map_err(|e| self.screen(e))
    }

    /// `e` as a caller of this plugin may see it: with [`PluginError::withheld`] applied when
    /// the plugin receives environment variables, whose values its text can quote (config.md,
    /// section 1.3.1). Every error that reaches a caller from a plugin answer passes here.
    pub(crate) fn screen(&self, e: PluginError) -> PluginError {
        screen(self.withholds_text(), e)
    }

    /// Whether the plugin receives environment variables, so that the text it writes reaches
    /// no caller. A caller that turns a successful result into a notice, an error or a log line
    /// of its own checks this first, because the result can quote a granted value.
    #[must_use]
    pub fn withholds_text(&self) -> bool {
        self.conn.shared.stderr_withheld
    }

    /// Refuse a hook that the plugin did not offer.
    pub(crate) fn require_offered(&self, kind: HookKind, id: &str) -> Result<(), PluginError> {
        if self.offers(kind, id) {
            return Ok(());
        }
        Err(PluginError::Usage(
            HostText::HookNotOffered {
                name: self.name().to_owned(),
                kind: kind.as_str().to_owned(),
                id: id.to_owned(),
            }
            .to_string(),
        ))
    }

    /// When a request of `kind` that starts now runs out of time (section 6.3).
    pub(crate) fn hook_deadline(&self, kind: HookKind) -> Instant {
        self.timeouts.deadline_from(Instant::now(), kind)
    }

    /// Wait until `deadline` for one of the `maxInFlight` request slots.
    fn slot(&self, deadline: Instant) -> Result<Slot<'_>, PluginError> {
        match self.inflight_tx.send_deadline((), deadline) {
            Ok(()) => Ok(Slot(&self.inflight_rx)),
            Err(_) => Err(self.conn.timeout(HostPhrase::NoSlot.as_static())),
        }
    }

    /// The id of the next request, for a request sized before it is built (section 5.5.6).
    ///
    /// # Errors
    /// [`PluginError::RequestIdExhausted`] after the last id, which also shuts the plugin down.
    pub(crate) fn request_id(&self) -> Result<RequestId, PluginError> {
        self.conn.allocate_id()
    }

    /// Ask every pending request to stop, for example after a user interrupt.
    ///
    /// Each waiting caller sends `$/cancelRequest`, discards the answer and
    /// returns [`PluginError::Cancelled`]. A reply that arrived before the
    /// cancel stands, judged against its deadline as usual. A binary request
    /// whose write is still unfinished kills the plugin at once as a timeout.
    /// A plugin that stays silent is killed after the grace period.
    pub fn cancel_pending(&self) {
        self.conn.cancel_all();
    }

    /// The failure that ended the plugin, if it has ended.
    #[must_use]
    pub fn failure(&self) -> Option<PluginError> {
        self.conn.dead().map(|e| self.screen(e))
    }

    /// Run the shutdown sequence: `shutdown`, `exit`, then a kill after the
    /// exit timer and a wait of up to five seconds for the reap and the
    /// cleanup after it, such as the removal of the run copy.
    ///
    /// Descendants that left the plugin's process group are killed first,
    /// while the walk can still find them through their parents.
    #[must_use]
    pub fn shutdown(self) -> Shutdown {
        let shared = Arc::clone(&self.conn.shared);
        shared.shutting_down.store(true, Ordering::SeqCst);
        // A descendant that left the group is lost to the final walk once its
        // parent exits, so it goes now. No snapshot is kept across the waits.
        shared.group.kill_strays();
        // A plugin that a failure already ended is not asked; that failure is the reason.
        let mut acknowledged = false;
        let mut refused = self.conn.dead();
        // The plugin's output or process ended before it answered `shutdown`.
        let mut left_unanswered = false;
        if refused.is_none() {
            if let Some(hook) = &shared.shutdown_request_hook {
                (hook.0)();
            }
            match self
                .conn
                .request::<()>(method::SHUTDOWN, None, self.timeouts.shutdown, false)
            {
                Ok(w) if w.is_null() => acknowledged = true,
                Ok(_) => {
                    refused = Some(PluginError::ProtocolViolation(
                        HostPhrase::ShutdownNotNull.as_static().into(),
                    ));
                }
                // While shutting down, an end of the stream or of the process fails the
                // waiting request with a usage error, so the plugin left without an answer.
                Err(PluginError::Usage(_)) => left_unanswered = true,
                Err(e) => refused = Some(e),
            }
            if acknowledged {
                // Before `exit`, so the waiter sees it when the leader leaves.
                shared.group.acknowledge();
            }
            let _ = self
                .conn
                .notify::<()>(method::EXIT, None, self.timeouts.exit);
        }
        // Closing the pipe ends the writer after it flushes `exit`.
        lock(&shared.frames).take();
        // The exit timer covers the plugin's own exit only. The waiter then reaps the leader
        // and kills what is left of its group, which the wait for the reap below covers.
        let exited = shared.group.wait_exited(self.timeouts.exit);
        let left = exited && !shared.group.forced();
        // After an exit the waiter owns the teardown, so only a leader that is still running
        // is killed here.
        shared.group.kill_unless_exited();
        // The waiter reaps a killed leader; its status belongs in the report. The cleanup after
        // the reap, such as the removal of the run copy, ends within the same wait or the
        // shutdown is not clean.
        let reap_start = Instant::now();
        let _ = shared.group.wait_reaped(REAP_WAIT);
        let cleanup_incomplete = !shared
            .group
            .wait_done(shared.cleanup_wait.saturating_sub(reap_start.elapsed()));
        if let Some(hook) = &shared.drain_hook {
            (hook.0)();
        }
        // Output that is still in the pipes counts against the caps, so read
        // both streams to the end before the verdict.
        // A reader that is still running when the wait ends has not finished
        // its accounting.
        let stderr_drained =
            shared.stderr_done.recv_timeout(DRAIN_WAIT) != Err(RecvTimeoutError::Timeout);
        let stdout_drained =
            shared.reader_done.recv_timeout(DRAIN_WAIT) != Err(RecvTimeoutError::Timeout);
        let violation = shared.ended_by_violation();
        if left_unanswered {
            refused = Some(PluginError::Exited {
                plugin: shared.name.clone(),
                status: shared
                    .group
                    .status()
                    .unwrap_or_else(|| HostPhrase::StatusUnknown.as_static().into()),
                stderr: shared.stderr_tail(),
            });
        }
        Shutdown {
            accounting_incomplete: !(stderr_drained && stdout_drained),
            violation,
            acknowledged,
            refused: refused.map(|e| screen(shared.stderr_withheld, e)),
            left,
            status: shared.group.exit_status(),
            teardown: shared.group.teardown(),
            cleanup_incomplete,
        }
    }

    /// What the teardowns of this plugin left undone so far, for example
    /// after a failure killed it.
    #[must_use]
    pub fn teardown(&self) -> Teardown {
        self.conn.shared.group.teardown()
    }
}

/// How [`Plugin::shutdown`] ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is an independent fact of the shutdown that `clean` reads"
)]
pub struct Shutdown {
    /// The plugin answered `shutdown` with `null`, and no failure had ended
    /// it before.
    pub acknowledged: bool,
    /// Why the plugin did not acknowledge `shutdown`, or `None` when it did: the
    /// failure that had already ended it, so it was not asked; the error that
    /// the request ended with, such as an error answer, an exit or a timeout;
    /// or a protocol violation for an answer that is not `null`.
    pub refused: Option<PluginError>,
    /// The plugin left on its own, without a kill.
    pub left: bool,
    /// The host's cleanup after the reap, such as the removal of the run copy, was still
    /// running when the wait for it ended. A copy that the cleanup did not remove before the
    /// host exits stays for a later sweep.
    pub cleanup_incomplete: bool,
    /// The leader's exit status, or `None` if it was not reaped by the end
    /// of the shutdown or the wait for it failed.
    pub status: Option<ExitStatus>,
    /// What the teardowns left undone.
    pub teardown: Teardown,
    /// The protocol violation that ended the plugin, such as output past a
    /// cap that arrived after the shutdown acknowledgement. A refused frame
    /// or message of the plugin is named without its reason, which can quote
    /// the document.
    pub violation: Option<String>,
    /// A standard output or standard error reader was still running when the
    /// drain wait ended, for example because a descendant holds the pipe, so
    /// output may be uncounted.
    pub accounting_incomplete: bool,
}

impl Shutdown {
    /// The plugin answered `shutdown`, left on its own with status 0
    /// (plugin-protocol.md section 3), the teardowns left nothing
    /// running that they found, and the host's cleanup ended within its wait.
    #[must_use]
    pub fn clean(&self) -> bool {
        self.clean_but_for_cleanup() && !self.cleanup_incomplete
    }

    /// [`Self::clean`] whatever the host's cleanup after the reap did: the plugin answered
    /// `shutdown`, left on its own with status 0, and the teardowns left nothing running that
    /// they found.
    #[must_use]
    pub fn clean_but_for_cleanup(&self) -> bool {
        self.violation.is_none()
            && !self.accounting_incomplete
            && self.acknowledged
            && self.left
            && self.status.is_some_and(|s| s.success())
            && self.teardown.is_complete()
    }

    /// What the shutdown of the plugin `plugin` adds to the verdict of a run that counts the
    /// plugin's output: the protocol violation that ended it, such as output past a cap that
    /// the final drain read, or, when a reader outlasted the drain wait, that some of the
    /// output went uncounted. `None` when the run counted all of it within the caps.
    #[must_use]
    pub fn run_failure(&self, plugin: &str) -> Option<String> {
        self.violation.clone().or_else(|| {
            self.accounting_incomplete
                .then(|| messages::named(plugin, HostPhrase::DrainIncomplete.as_static()))
        })
    }
}

struct Slot<'a>(&'a Receiver<()>);

/// One frame for the writer: the header and the body apart, so the body is never copied, and
/// for a binary request the [`Written`] half of its [`WriteReceipt`]: the writer gives the
/// in-flight reservation back and signals the caller once the frame is written
/// (plugin-protocol.md section 5.5.6, step 2).
pub(crate) struct Outgoing {
    header: Vec<u8>,
    body: Vec<u8>,
    written: Option<Written>,
}

impl Outgoing {
    /// The frame for `body`, with no reservation and no caller that waits for its write.
    pub(crate) fn new(body: Vec<u8>) -> Self {
        Self {
            header: frame_header(body.len()),
            body,
            written: None,
        }
    }

    /// The frame for `body`, holding `held` until it is written, and the receipt the caller
    /// waits on for the write (section 6.3: the hook timer governs the write too).
    pub(crate) fn held(body: Vec<u8>, held: Reservation) -> (Self, WriteReceipt) {
        let held = Arc::new(Mutex::new(Some(held)));
        let call = Call::new(WriteState::Pending);
        let frame = Self {
            written: Some(Written {
                held: Arc::clone(&held),
                call: Arc::clone(&call),
            }),
            ..Self::new(body)
        };
        (frame, WriteReceipt { held, call })
    }
}

/// The writer's half of a [`WriteReceipt`]. Dropped unwritten, it records the write as failed.
struct Written {
    held: Arc<Mutex<Option<Reservation>>>,
    call: Arc<Call>,
}

impl Written {
    /// The frame is written: record it, then give the reservation back. The release takes the
    /// budget's lock, which every binary request shares, so a stamp taken after it could make a
    /// write that finished in time look late.
    fn finish(self) {
        self.call.wrote(true);
        lock(&self.held).take();
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        // After `finish` the write is recorded, so this changes nothing.
        self.call.wrote(false);
    }
}

/// The caller's half of a binary frame: the call where the writer records the end of the
/// frame's write. Its drop gives the reservation back if the writer has not, so every return
/// of the call releases it.
pub(crate) struct WriteReceipt {
    held: Arc<Mutex<Option<Reservation>>>,
    call: Arc<Call>,
}

impl Drop for WriteReceipt {
    fn drop(&mut self) {
        lock(&self.held).take();
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let _ = self.0.try_recv();
    }
}

/// The lifetime cap (threat model 5.5) holds whatever the plugin does, with or
/// without a request in flight. The same thread applies the stalled-frame
/// rule, checking ten times per `stall`. Dropping the `stop` sender ends it.
fn spawn_watchdog(shared: &Arc<Shared>, stop: Receiver<()>, cap: Duration, stall: Duration) {
    let shared = Arc::clone(shared);
    let tick = (stall / 10).max(Duration::from_millis(10));
    thread::spawn(move || {
        let end = Instant::now() + cap;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                shared.fail(PluginError::Timeout {
                    plugin: shared.name.clone(),
                    what: messages::wall_clock_cap(cap),
                });
                return;
            }
            if stop.recv_timeout(tick.min(left))
                != Err(crossbeam_channel::RecvTimeoutError::Timeout)
            {
                return;
            }
            if lock(&shared.dead).is_some() {
                return;
            }
            if shared.stalled(stall) {
                return shared.violation(messages::frame_stalled(stall));
            }
        }
    });
}

/// The resource limit that a leader's exit status shows it hit, if any.
#[cfg(unix)]
fn limit_hit(status: ExitStatus, caps: &RunCaps) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    // On Linux the launcher relays a plugin that a signal ended as exit code
    // 128 plus the signal number.
    let relayed = || {
        status
            .code()
            .filter(|_| cfg!(target_os = "linux"))
            .and_then(|c| c.checked_sub(128))
            .filter(|&n| n > 0)
    };
    let sig = status.signal().or_else(relayed)?;
    if sig == rustix::process::Signal::XCPU.as_raw() {
        Some(messages::cpu_limit(caps.cpu_time))
    } else if sig == rustix::process::Signal::XFSZ.as_raw() {
        Some(messages::file_limit(caps.file_size))
    } else {
        None
    }
}

#[cfg(not(unix))]
fn limit_hit(_status: ExitStatus, _caps: &RunCaps) -> Option<String> {
    None
}

/// The command that starts the plugin: through the launcher on Unix,
/// directly elsewhere. The environment holds only the host's baseline and the variables of
/// `spec.env`, which may not name a baseline variable (plugin-protocol.md, section 11.1).
///
/// The baseline is `PATH`, the spec's `path_env`, which the trust gate checked and recorded
/// ([`plugin_path_env`] on each platform), and on Unix `LANG=C.UTF-8`. On Windows it adds the
/// host's own `SystemRoot`, a system location, with no `LANG`.
#[cfg_attr(
    not(unix),
    expect(
        clippy::unnecessary_wraps,
        reason = "only the Unix launcher path can fail"
    )
)]
fn plugin_command(
    spec: &PluginSpec,
    launch: &Launch,
    cfg: &HostConfig,
) -> Result<Command, PluginError> {
    // The trust gate refuses these names first; a gate that skipped the check fails here, so
    // no variable of `spec.env` replaces a baseline value.
    if let Some((name, _)) = spec
        .env
        .iter()
        .find(|(name, _)| crate::trust::is_host_set_env_name(name))
    {
        return Err(PluginError::Usage(crate::messages::trust::env_host_set(
            name,
        )));
    }
    // Every value that reaches the child is redacted from the host's output from now on.
    crate::granted::register(&spec.env);
    let granted = spec.env.iter().map(|(k, v)| (k.as_str(), v.expose()));
    #[cfg(unix)]
    {
        let env = [("PATH", spec.path_env.as_str()), ("LANG", "C.UTF-8")]
            .into_iter()
            .chain(granted);
        let c = &cfg.caps;
        let limits = crate::launch::Limits {
            cpu_secs: c.cpu_time.as_secs() + u64::from(c.cpu_time.subsec_nanos() > 0),
            open_files: c.open_files,
            file_size: c.file_size,
            memory: c.memory,
        };
        let launcher = cfg.launcher.path().map_err(|e| match e {
            crate::launch::LaunchError::NotInstalled => PluginError::LauncherNotInstalled,
            e @ crate::launch::LaunchError::CurrentExe(_) => {
                PluginError::SpawnFailed(messages::named(&spec.name, &e.to_string()))
            }
        })?;
        Ok(crate::launch::command(
            &launcher,
            limits,
            cfg.launcher_sweep,
            None,
            launch.program(),
            &spec.args,
            env,
        ))
    }
    #[cfg(not(unix))]
    {
        let _ = cfg;
        let mut cmd = Command::new(launch.program());
        cmd.args(&spec.args)
            .env_clear()
            .envs(std::env::var_os("SystemRoot").map(|root| ("SystemRoot", root)))
            .env("PATH", &spec.path_env)
            .envs(granted);
        Ok(cmd)
    }
}

/// The `PATH` that a code plugin starts with, which the trust gate checks and records: on Unix
/// `/usr/bin:/bin`, on Windows `<SystemRoot>\System32` for the host's `SystemRoot`. The host
/// never passes its own `PATH`. A Windows host without `SystemRoot` gets an empty value, which
/// the trust gate refuses.
#[must_use]
pub fn plugin_path_env() -> String {
    #[cfg(unix)]
    {
        "/usr/bin:/bin".to_owned()
    }
    #[cfg(not(unix))]
    {
        windows_path_env(std::env::var_os("SystemRoot"))
    }
}

/// The Windows `PATH` for the host's `SystemRoot` value `root`: `<root>\System32`, or empty
/// when the host has no `SystemRoot`.
#[cfg(not(unix))]
fn windows_path_env(root: Option<std::ffi::OsString>) -> String {
    root.map(|root| {
        Path::new(&root)
            .join("System32")
            .to_string_lossy()
            .into_owned()
    })
    .unwrap_or_default()
}

/// The most bytes that one write to a plugin's standard input hands over, so a write that the
/// run budget admits is short.
const WRITE_CHUNK: usize = 64 << 10;

/// How long the writer waits for room in a full pipe before it asks the run budget again.
#[cfg(target_os = "linux")]
const WRITE_WAIT: Duration = Duration::from_millis(20);

/// Why the writer stopped a frame.
enum WriteStop {
    /// The whole-run budget broke, before this write or while the writer waited.
    Breach(String),
    /// The pipe broke or the plugin closed it.
    Failed,
}

/// Put the writer's end of the plugin's standard input in nonblocking mode.
#[cfg(unix)]
fn set_nonblocking(stdin: &ChildStdin) -> io::Result<()> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    let flags = fcntl_getfl(stdin)?;
    fcntl_setfl(stdin, flags | OFlags::NONBLOCK)?;
    Ok(())
}

/// Write `bytes` to the plugin, in writes of at most [`WRITE_CHUNK`] bytes. The run budget
/// admits each write under the lock that publishes a breach ([`RunBudget::admit`]), so a byte
/// is written only while no plugin of the run has broken it. On Unix the pipe is nonblocking,
/// so the lock is held for one short system call and never while the plugin does not read: a
/// full pipe is waited on outside the lock, and the budget is asked again. On other systems the
/// pipe blocks, so each write is admitted just before it, outside the lock. `written`, a test
/// seam, hears the size of each write.
fn write_admitted(
    stdin: &mut ChildStdin,
    bytes: &[u8],
    budget: &RunBudget,
    written: Option<&ReadHook>,
) -> Result<(), WriteStop> {
    let mut rest = bytes;
    while !rest.is_empty() {
        let chunk = &rest[..rest.len().min(WRITE_CHUNK)];
        #[cfg(unix)]
        let attempt = budget.admit(|| stdin.write(chunk));
        #[cfg(not(unix))]
        let attempt = budget.admit(|| ()).map(|()| stdin.write(chunk));
        match attempt.map_err(WriteStop::Breach)? {
            Ok(0) => return Err(WriteStop::Failed),
            Ok(n) => {
                if let Some(hook) = written {
                    (hook.0)(n as u64);
                }
                rest = &rest[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            #[cfg(unix)]
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_writable(stdin),
            Err(_) => return Err(WriteStop::Failed),
        }
    }
    Ok(())
}

/// Wait up to [`WRITE_WAIT`] for room in the plugin's standard input.
#[cfg(target_os = "linux")]
fn wait_writable(stdin: &ChildStdin) {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let mut fds = [PollFd::new(stdin, PollFlags::OUT)];
    let wait = Timespec {
        tv_sec: 0,
        tv_nsec: i64::from(WRITE_WAIT.subsec_nanos()),
    };
    // A failed poll only shortens the wait: the next write finds what changed.
    let _ = poll(&mut fds, Some(&wait));
}

/// Wait before the next write to a full pipe. This build has no poll call, so the wait is a
/// short sleep.
#[cfg(all(unix, not(target_os = "linux")))]
fn wait_writable(_stdin: &ChildStdin) {
    thread::sleep(Duration::from_millis(1));
}

/// Why `launch` cannot start, when its program's `#!` line names an interpreter that does not
/// exist ([`crate::launch::missing_interpreter`]). The lookup can wait on a mount that does not
/// answer, so it runs on a thread of its own, outside the run budget's lock, and the start waits
/// for it no longer than the `initialize` timeout, which a plugin whose `exec` waited as long
/// would miss too. A lookup past that wait fails the start with `plugin-timeout`; a lookup
/// thread that cannot start leaves the answer to the launcher.
#[cfg(unix)]
fn interpreter_refusal(
    spec: &PluginSpec,
    launch: &Launch,
    cfg: &HostConfig,
) -> Option<PluginError> {
    let program = launch.program().to_path_buf();
    #[cfg(any(test, feature = "test-support"))]
    let hook = cfg.interpreter_lookup_hook.clone();
    let (found_tx, found) = bounded::<Option<String>>(1);
    thread::Builder::new()
        .spawn(move || {
            #[cfg(any(test, feature = "test-support"))]
            if let Some(hook) = &hook {
                hook.call();
            }
            // The start may have stopped waiting; the answer then has no reader.
            let _ = found_tx.send(crate::launch::missing_interpreter(&program));
        })
        .ok()?;
    match found.recv_timeout(cfg.timeouts.initialize) {
        Ok(detail) => detail.map(|d| PluginError::SpawnFailed(messages::named(&spec.name, &d))),
        Err(RecvTimeoutError::Timeout) => Some(PluginError::Timeout {
            plugin: spec.name.clone(),
            what: HostPhrase::InterpreterLookup.as_static().to_owned(),
        }),
        Err(RecvTimeoutError::Disconnected) => None,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "the catalog calls take more lines than the former literals; the body is unchanged"
)]
fn spawn(spec: &PluginSpec, mut launch: Launch, cfg: &HostConfig) -> Result<Conn, StartError> {
    let spawn_failed = |e: io::Error| StartError {
        error: PluginError::SpawnFailed(messages::named(&spec.name, &e.to_string())),
        teardown: Teardown::default(),
    };
    let mut cmd = plugin_command(spec, &launch, cfg).map_err(|error| StartError {
        error,
        teardown: Teardown::default(),
    })?;
    cmd.current_dir(launch.cwd())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    crate::process::leader::lead(&mut cmd);
    let child = slopvac_fs::fork_fence::spawn(&mut cmd).map_err(spawn_failed)?;
    let group = Group::register(child.id(), cfg.process_table.clone());
    let mut leader = Leader::new(child);
    let (Some(stdin), Some(stdout), Some(stderr)) = leader.take_pipes() else {
        group.finish(leader, LeaderWait::NotSeen, || {});
        return Err(StartError {
            error: PluginError::SpawnFailed(messages::named(
                &spec.name,
                HostPhrase::MissingPipes.as_static(),
            )),
            teardown: group.teardown(),
        });
    };
    // Each write to the plugin is admitted by the run budget under its lock, so the write must
    // return at once rather than wait for the plugin to read.
    #[cfg(unix)]
    if let Err(e) = set_nonblocking(&stdin) {
        group.finish(leader, LeaderWait::NotSeen, || {});
        return Err(StartError {
            error: PluginError::SpawnFailed(messages::named(&spec.name, &e.to_string())),
            teardown: group.teardown(),
        });
    }
    let (frames_tx, frames_rx) = bounded::<Outgoing>(2 * cfg.max_in_flight + 4);
    let (stderr_done_tx, stderr_done) = bounded::<()>(0);
    let (reader_done_tx, reader_done) = bounded::<()>(0);
    let (limits_ready, limits_rx) = bounded::<()>(1);
    let (watchdog_stop, watchdog_rx) = bounded::<()>(0);
    let shared = Arc::new(Shared {
        name: spec.name.clone(),
        group,
        pending: Mutex::new(HashMap::new()),
        dead: Mutex::new(None),
        max_body: AtomicUsize::new(PRE_INIT_MAX_BODY),
        shutting_down: AtomicBool::new(false),
        frames: Mutex::new(Some(frames_tx)),
        stderr: Mutex::new(VecDeque::new()),
        stderr_done,
        reader_done,
        caps: cfg.caps,
        budget: Arc::clone(&cfg.budget),
        stderr_read_hook: cfg.stderr_read_hook.clone(),
        drain_hook: cfg.drain_hook.clone(),
        shutdown_request_hook: cfg.shutdown_request_hook.clone(),
        release_hook: cfg.release_hook.clone(),
        #[cfg(any(test, feature = "test-support"))]
        reply_hook: cfg.reply_hook.clone(),
        #[cfg(any(test, feature = "test-support"))]
        in_time_hook: cfg.in_time_hook.clone(),
        #[cfg(any(test, feature = "test-support"))]
        wait_hook: cfg.wait_hook.clone(),
        #[cfg(any(test, feature = "test-support"))]
        cancel_hook: cfg.cancel_hook.clone(),
        released: Mutex::new(None),
        stderr_log: cfg.stderr_log,
        stderr_withheld: !spec.env.is_empty(),
        stderr_seen: AtomicBool::new(false),
        exit_timeout: cfg.timeouts.exit,
        #[cfg(any(test, feature = "test-support"))]
        cleanup_wait: cfg.cleanup_wait,
        #[cfg(not(any(test, feature = "test-support")))]
        cleanup_wait: REAP_WAIT,
        stream: Activity::new(),
    });
    {
        let shared = Arc::clone(&shared);
        // The waiter owns the copy, so it goes only after the reap, however long that takes.
        let copy = launch.take_copy();
        #[cfg(any(test, feature = "test-support"))]
        let cleanup_hook = cfg.cleanup_hook.clone();
        thread::spawn(move || {
            // Kill the group while the exited leader still holds its ids, then reap.
            let wait = leader.wait_exit();
            shared.group.finish(leader, wait, move || {
                #[cfg(any(test, feature = "test-support"))]
                if let Some(hook) = cleanup_hook {
                    (hook.0)(Box::new(move || drop(copy)));
                    return;
                }
                drop(copy);
            });
            shared.on_process_exit();
        });
    }
    spawn_watchdog(
        &shared,
        watchdog_rx,
        cfg.caps.wall_clock,
        cfg.timeouts.stalled_frame,
    );
    let writer = Arc::clone(&shared);
    #[cfg(any(test, feature = "test-support"))]
    let hooks = (cfg.write_hook.clone(), cfg.written_hook.clone());
    thread::spawn(move || {
        let mut stdin = stdin;
        // Each frame goes once the writer writes it. A binary frame first gives its reservation
        // back and tells its caller.
        for frame in &frames_rx {
            #[cfg(any(test, feature = "test-support"))]
            if let Some(hook) = &hooks.0 {
                (hook.0)((frame.header.len() + frame.body.len()) as u64);
            }
            #[cfg(any(test, feature = "test-support"))]
            let written = hooks.1.as_ref();
            #[cfg(not(any(test, feature = "test-support")))]
            let written = None;
            let sent = write_admitted(&mut stdin, &frame.header, &writer.budget, written)
                .and_then(|()| write_admitted(&mut stdin, &frame.body, &writer.budget, written));
            match sent {
                Ok(()) => {}
                // A breach of the whole-run budget, by any plugin of the run, stops the frame
                // at once: no byte goes after it, even of a frame that has started, and the
                // plugin is ended, so it never holds a whole request sent after the breach.
                Err(WriteStop::Breach(m)) => {
                    writer.fail(PluginError::ProtocolViolation(
                        messages::named(&writer.name, &m).into(),
                    ));
                    break;
                }
                Err(WriteStop::Failed) => {
                    // The end is latched while the frame and its receipt still exist, so a
                    // caller that waits on the write finds that end, not a closed connection.
                    writer.on_write_failed();
                    break;
                }
            }
            if let Some(written) = frame.written {
                written.finish();
            }
        }
        // After a failed write nothing more is sent: give back what is queued now. A later
        // send finds the channel closed and its frame goes with the error.
        frames_rx.try_iter().for_each(std::mem::drop);
    });
    {
        let shared = Arc::clone(&shared);
        // Stderr lines go to the caller's subscriber, not only a global one.
        let log = tracing::dispatcher::get_default(Clone::clone);
        thread::spawn(move || {
            tracing::dispatcher::with_default(&log, || {
                stderr_loop(&shared, stderr, stderr_done_tx);
            });
        });
    }
    {
        let shared = Arc::clone(&shared);
        // The reader logs dropped replies to the caller's subscriber too.
        let log = tracing::dispatcher::get_default(Clone::clone);
        thread::spawn(move || {
            let _done = reader_done_tx;
            tracing::dispatcher::with_default(&log, || {
                reader_loop(&shared, stdout, &limits_rx);
            });
        });
    }
    Ok(Conn {
        shared,
        ids: IdAllocator::with_max(MAX_REQUEST_ID),
        cancel_grace: cfg.timeouts.cancel_grace,
        limits_ready: Some(limits_ready),
        _watchdog_stop: watchdog_stop,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The Windows `PATH` is the `System32` directory of the host's `SystemRoot`, and empty
    /// without one (plugin-protocol.md, section 11.1).
    #[cfg(windows)]
    #[test]
    fn the_windows_path_is_the_system32_directory_of_system_root() {
        let root = std::ffi::OsString::from(r"C:\Windows");
        assert_eq!(windows_path_env(Some(root)), r"C:\Windows\System32");
        assert_eq!(windows_path_env(None), "");
    }

    /// The host advertises the core's default `maxMessageBytes`, so changing the constant
    /// changes what the host offers.
    #[test]
    fn the_default_message_limit_is_the_core_constant() {
        assert_eq!(
            u64::try_from(HostConfig::default().max_message_bytes).ok(),
            Some(slopvac_plugin::DEFAULT_MAX_MESSAGE_BYTES)
        );
    }

    #[test]
    fn ids_count_up_and_stop_at_the_maximum() {
        let ids = IdAllocator::with_max(3);
        let got: Vec<_> = (0..4).map(|_| ids.next_id()).collect();
        assert_eq!(got[0], Ok(1));
        assert_eq!(got[2], Ok(3));
        assert_eq!(got[3], Err(PluginError::RequestIdExhausted));
        assert_eq!(ids.next_id(), Err(PluginError::RequestIdExhausted));
    }

    /// A moment `secs` after a fixed base; the deadline of the table below is `at(60)`.
    fn at(secs: u64) -> Instant {
        static BASE: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
        *BASE + Duration::from_secs(secs)
    }

    fn done(secs: u64) -> WriteState {
        WriteState::Done(at(secs))
    }

    use Verdict::{Cancel, Deadline, Discarded, Late, Stands};
    use WriteState::{Pending, Untracked};

    const MISSED: Verdict = Verdict::Unwritten(Unwritten::Missed);

    /// The decision table of [`decide`], with the deadline at `at(60)`: the reply recorded at
    /// `reply`, the write, a cancel that found the write ended and the reply in (`cancel`),
    /// and the caller deciding at `now`. The events are given, so no clock and no thread
    /// decides the case.
    #[rstest::rstest]
    #[case::row1_late_beside_a_cancel(Some(70), done(5), Some((true, false)), 80, Some(Late(None)))]
    #[case::row1_late_with_the_write_blocked(
        Some(70),
        Pending,
        None,
        80,
        Some(Late(Some(Unwritten::Missed)))
    )]
    #[case::row2_cancel_before_the_write_after_a_reply(Some(10), done(20), Some((false, true)), 30, Some(MISSED))]
    #[case::row2_cancel_before_the_write_at_the_deadline(None, done(20), Some((false, false)), 80, Some(MISSED))]
    #[case::row3_reply_after_the_cancel(Some(30), done(5), Some((true, false)), 40, Some(Discarded))]
    #[case::row3_reply_after_the_cancel_no_write_wait(Some(30), Untracked, Some((true, false)), 40, Some(Discarded))]
    #[case::row4_reply_and_write_before_the_cancel(Some(10), done(20), Some((true, true)), 30, Some(Stands))]
    #[case::row4_reply_in_time_caller_wakes_late(Some(10), Untracked, None, 80, Some(Stands))]
    #[case::row5_cancel_after_the_write_no_reply(None, done(5), Some((true, false)), 30, Some(Cancel))]
    #[case::row6_deadline_without_a_reply(None, done(5), None, 80, Some(Deadline))]
    #[case::row6_write_unfinished_at_the_deadline(Some(10), Pending, None, 80, Some(MISSED))]
    #[case::write_after_the_deadline(Some(10), done(70), None, 80, Some(MISSED))]
    #[case::failed_write(
        Some(10),
        WriteState::Failed,
        None,
        30,
        Some(Verdict::Unwritten(Unwritten::Failed))
    )]
    #[case::reply_in_time_waits_for_its_write(Some(10), Pending, None, 30, None)]
    #[case::nothing_before_the_deadline(None, done(5), None, 30, None)]
    fn the_recorded_events_decide_the_call(
        #[case] reply: Option<u64>,
        #[case] write: WriteState,
        #[case] cancel: Option<(bool, bool)>,
        #[case] now: u64,
        #[case] want: Option<Verdict>,
    ) {
        let events = Events {
            reply: reply.map(|secs| (at(secs), Ok(json!("answer").into()))),
            replied: reply.is_some(),
            write,
            cancel: cancel.map(|(written, replied)| Seen { written, replied }),
        };
        assert_eq!(decide(&events, at(60), at(now)), want, "{events:?}");
    }

    /// A cancel records what was recorded before it and nothing after: here the reply came
    /// first and the write ended later.
    #[test]
    fn a_cancel_records_the_events_that_came_before_it() {
        let call = Call::new(WriteState::Pending);
        assert!(
            call.deliver(Ok(json!(1).into())),
            "the first reply is recorded"
        );
        call.cancel();
        call.wrote(true);
        assert!(
            !call.deliver(Ok(json!(2).into())),
            "a second reply is dropped"
        );
        let events = lock(&call.events);
        let seen = Seen {
            written: false,
            replied: true,
        };
        assert_eq!(events.cancel, Some(seen));
        assert!(matches!(events.write, WriteState::Done(_)), "{events:?}");
    }

    /// The writer stamps a binary frame when it finishes, and that stamp alone decides whether
    /// the write was in time (section 6.3). A caller that checks late finds the write already
    /// recorded, so a write finished after the deadline must still count as missed.
    #[rstest::rstest]
    #[case::before_the_deadline(false, None)]
    #[case::after_the_deadline(true, Some(Unwritten::Missed))]
    fn the_write_stamp_decides_whether_a_buffered_receipt_was_in_time(
        #[case] late: bool,
        #[case] want: Option<Unwritten>,
    ) {
        let budget = Arc::new(InFlightBudget::new(1024));
        let (frame, receipt) = Outgoing::held(vec![0; 8], budget.reserve(8).unwrap());
        let now = Instant::now();
        let deadline = if late {
            now.checked_sub(Duration::from_millis(1)).unwrap()
        } else {
            now + Duration::from_secs(60)
        };
        frame.written.unwrap().finish();
        assert_eq!(lock(&receipt.call.events).unwritten_by(deadline), want);
    }

    fn short_hook() -> Timeouts {
        Timeouts {
            hook: Duration::from_secs(1),
            provider: Duration::from_secs(5),
            ..Timeouts::default()
        }
    }

    /// The binary hook's deadline is exactly the call start plus the configured hook timer
    /// (section 6.3): not the provider timer, and not a later instant.
    #[test]
    fn the_binary_hook_deadline_is_the_start_plus_the_hook_timer() {
        let timeouts = short_hook();
        let start = Instant::now();
        assert_eq!(
            timeouts.deadline_from(start, HookKind::BinaryExtractor),
            start + timeouts.hook
        );
        assert_eq!(
            timeouts.deadline_from(start, HookKind::Provider),
            start + timeouts.provider
        );
    }

    /// A write that finishes well inside the binary hook's own deadline is in time, and one
    /// that finishes after it is missed, so a blocked write is killed at the configured timer
    /// and not at a later one (a doubled deadline would judge the second case in time). The
    /// deadline comes from `deadline_from`, and the writer's stamp is taken now, so the call
    /// start is placed either side of the timer. The margins are tens of seconds, so a runner
    /// that pauses this test between taking the start and stamping the write cannot flip the
    /// in-time case.
    #[rstest::rstest]
    #[case::inside_the_timer(Duration::from_secs(30), None)]
    #[case::past_the_timer(Duration::from_secs(90), Some(Unwritten::Missed))]
    fn a_write_is_judged_against_the_binary_hook_deadline(
        #[case] age: Duration,
        #[case] want: Option<Unwritten>,
    ) {
        let timeouts = Timeouts {
            hook: Duration::from_secs(60),
            provider: Duration::from_secs(300),
            ..Timeouts::default()
        };
        let budget = Arc::new(InFlightBudget::new(1024));
        let (frame, receipt) = Outgoing::held(vec![0; 8], budget.reserve(8).unwrap());
        let started = Instant::now().checked_sub(age).unwrap();
        let deadline = timeouts.deadline_from(started, HookKind::BinaryExtractor);
        frame.written.unwrap().finish();
        assert_eq!(
            lock(&receipt.call.events).unwritten_by(deadline),
            want,
            "a call that started {age:?} ago, against a {:?} hook timer",
            timeouts.hook
        );
    }

    /// The writer stamps a binary frame before it gives the reservation back. The release
    /// takes the budget's lock, which every binary request shares, so a stamp taken after it
    /// can make a write that finished in time look late. Here the lock stays taken until the
    /// stamp arrives.
    #[test]
    fn the_write_is_stamped_before_the_reservation_goes_back() {
        let budget = Arc::new(InFlightBudget::new(1024));
        let (frame, receipt) = Outgoing::held(vec![0; 8], budget.reserve(8).unwrap());
        let written = frame.written.unwrap();
        let busy = budget.hold_lock();
        let writer = std::thread::spawn(move || written.finish());
        let (events, _) = receipt
            .call
            .changed
            .wait_timeout_while(lock(&receipt.call.events), Duration::from_secs(20), |ev| {
                ev.write == WriteState::Pending
            })
            .unwrap();
        let stamped = matches!(events.write, WriteState::Done(_));
        drop(events);
        drop(busy);
        writer.join().unwrap();
        assert!(stamped, "the stamp waited for the budget's lock");
        drop(receipt);
        assert_eq!(budget.held(), 0, "the reservation came back");
    }

    /// Wakes the caller of `call` with no event recorded, as a spurious wake would, until
    /// the returned flag is set.
    fn keep_waking(call: &Arc<Call>) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        let stop = Arc::new(AtomicBool::new(false));
        let (call, flag) = (Arc::clone(call), Arc::clone(&stop));
        let waker = std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                call.record(|_| ());
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        (stop, waker)
    }

    /// A wake before the deadline with nothing recorded does not end the wait: the caller
    /// re-checks the absolute deadline after every wake, so the verdict comes at the deadline
    /// and not before it.
    #[test]
    fn a_wake_before_the_deadline_does_not_end_the_wait() {
        let call = Call::new(WriteState::Untracked);
        let (stop, waker) = keep_waking(&call);
        let deadline = Instant::now() + Duration::from_millis(300);
        let (verdict, reply) = call.decided(deadline, || {});
        let ended = Instant::now();
        stop.store(true, Ordering::SeqCst);
        waker.join().unwrap();
        assert_eq!(verdict, Deadline);
        assert!(reply.is_none());
        assert!(ended >= deadline, "ended {:?} early", deadline - ended);
    }

    /// The cancel grace holds through wakes with no reply: the wait ends at the grace and
    /// not at the first wake.
    #[test]
    fn a_wake_inside_the_cancel_grace_does_not_end_it() {
        let call = Call::new(WriteState::Untracked);
        let (stop, waker) = keep_waking(&call);
        let grace = Duration::from_millis(300);
        let started = Instant::now();
        let got = call.reply_within(grace);
        let waited = started.elapsed();
        stop.store(true, Ordering::SeqCst);
        waker.join().unwrap();
        assert!(got.is_none());
        assert!(waited >= grace, "waited {waited:?} of {grace:?}");
    }
}
