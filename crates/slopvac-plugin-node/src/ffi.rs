//! Every Node-API item of the addon. The `#[napi]` macros and the thread-safe function emit
//! `unsafe`, so this module alone allows it (docs/engineering.md, approved departures). The
//! module writes no `unsafe` block: everything here goes through napi-rs's safe API, and its one
//! hand-written `unsafe` is the declaration of `_exit`, the process exit of `stdio`.
#![allow(
    unsafe_code,
    reason = "the napi-rs macros expand to unsafe Node-API calls, and `_exit` is a C declaration"
)]
#![expect(
    clippy::needless_pass_by_value,
    reason = "a Node-API string argument arrives as an owned String; napi-rs takes no &str"
)]

use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};

use napi::bindgen_prelude::Buffer;
use napi::threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode};
use napi::{Error, Status};
use napi_derive::napi;
use slopvac_plugin::Context;

use crate::bridge::{Answer, Config, Dispatch, Request, plugin};
use crate::stdio;

/// The JavaScript dispatcher: it takes a [`Call`] and settles it.
pub type JsDispatch = ThreadsafeFunction<Call, (), Call, Status, false>;

/// The JavaScript wake-up for the exit: it takes the driver's exit status, for information, and
/// calls [`exit_process`] on the JavaScript thread. The status it ends with is the driver's.
pub type JsExit = ThreadsafeFunction<i32, (), i32, Status, false>;

/// One handler call, handed to the JavaScript dispatcher. It settles once, with
/// [`Call::resolve`] or [`Call::reject`]; a call dropped unsettled answers `internal-error`.
#[napi]
pub struct Call {
    hook: u32,
    payload: String,
    bytes: Mutex<Option<Vec<u8>>>,
    ctx: Context,
    reply: Mutex<Option<SyncSender<Answer>>>,
}

#[napi]
impl Call {
    /// The index of the hook in the declared list.
    #[napi(getter)]
    #[must_use]
    pub fn hook(&self) -> u32 {
        self.hook
    }

    /// The JSON of the handler's input.
    #[napi(getter)]
    #[must_use]
    pub fn payload(&self) -> String {
        self.payload.clone()
    }

    /// The bytes of a binary document, once; `null` for the other kinds.
    #[napi]
    pub fn take_bytes(&self) -> Option<Buffer> {
        self.bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .map(Buffer::from)
    }

    /// The request id.
    #[napi(getter)]
    #[must_use]
    pub fn request_id(&self) -> f64 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "request ids stay at or under 2^53 - 1 (MAX_REQUEST_ID), exact in a double"
        )]
        let id = self.ctx.request_id() as f64;
        id
    }

    /// Whether the host runs in offline mode.
    #[napi(getter)]
    #[must_use]
    pub fn offline(&self) -> bool {
        self.ctx.offline()
    }

    /// Whether the host cancelled this request.
    #[napi]
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.ctx.is_cancelled()
    }

    /// Whether the host granted the feature `name`.
    #[napi]
    #[must_use]
    pub fn has_feature(&self, name: String) -> bool {
        self.ctx.has_feature(&name)
    }

    /// Settle with the JSON of the handler's result.
    #[napi]
    pub fn resolve(&self, json: String) {
        self.settle(Answer::Resolved(json));
    }

    /// Settle with the JSON of the error the handler threw.
    #[napi]
    pub fn reject(&self, json: String) {
        self.settle(Answer::Rejected(json));
    }
}

impl Call {
    fn settle(&self, answer: Answer) {
        let sender = self
            .reply
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(sender) = sender {
            // The worker waits on the other end; a closed end means the driver gave up.
            let _ = sender.send(answer);
        }
    }
}

struct NodeDispatch(JsDispatch);

impl Dispatch for NodeDispatch {
    fn call(&self, request: Request) -> Answer {
        let (tx, rx) = sync_channel(1);
        let call = Call {
            hook: request.hook,
            payload: request.payload,
            bytes: Mutex::new(request.bytes),
            ctx: request.ctx,
            reply: Mutex::new(Some(tx)),
        };
        if self.0.call(call, ThreadsafeFunctionCallMode::NonBlocking) != Status::Ok {
            return Answer::Lost;
        }
        rx.recv().unwrap_or(Answer::Lost)
    }
}

/// Take descriptor 1 for frames and point it at standard error, once. The package calls it
/// when it loads, so nothing the plugin module writes reaches the frame stream.
///
/// # Errors
/// The `dup` or `dup2` failure.
#[napi]
pub fn take_stdout() -> napi::Result<()> {
    stdio::take().map_err(|e| Error::new(Status::GenericFailure, e.to_string()))
}

/// Serve the plugin `config` (JSON) on the process's standard streams, calling `dispatch`
/// for each handler call. It returns at once: the driver runs on threads of its own. When the
/// host is done it records status 0 after `shutdown` and 1 otherwise and calls `exit` on the
/// JavaScript thread, which must call [`exit_process`]. When that thread has not claimed the
/// exit within `stdio::EXIT_GRACE`, because a handler blocks it, a native thread ends the
/// process with the same status through `_exit`.
///
/// # Errors
/// The error's `code` tells the three apart without its message: `InvalidArg` for a plugin the
/// driver refuses (a name, an id, a value or a limit), `ObjectExpected` for a config that does
/// not decode, and `GenericFailure` for standard output that cannot be taken.
#[napi]
pub fn serve(config: String, dispatch: JsDispatch, exit: JsExit) -> napi::Result<()> {
    let config: Config = serde_json::from_str(&config)
        .map_err(|e| Error::new(Status::ObjectExpected, e.to_string()))?;
    let dispatch: Arc<dyn Dispatch> = Arc::new(NodeDispatch(dispatch));
    let plugin =
        plugin(&config, &dispatch).map_err(|e| Error::new(Status::InvalidArg, e.to_string()))?;
    stdio::serve(
        plugin,
        move |code| {
            // A queued call runs on the JavaScript thread once it is free. A call that fails
            // means the runtime is already ending the process, so there is nothing left to do.
            let _ = exit.call(code, ThreadsafeFunctionCallMode::Blocking);
        },
        hard_exit,
    )
    .map_err(|e| Error::new(Status::GenericFailure, e.to_string()))
}

/// End the process at once with the driver's exit status, through `_exit`: no
/// `process.on("exit")` listener, exit handler or destructor runs, so nothing can change the
/// status. It does nothing before the driver is done, or when the driver's deadline thread has
/// already claimed the exit and is ending the process.
#[napi]
pub fn exit_process() {
    stdio::exit(hard_exit);
}

// SAFETY: `_exit` is the POSIX call of the C library that every supported target links (the
// addon ships for macOS and Linux only). Its signature matches: it takes any `int` status,
// reads no memory of the caller and does not return, so a call from safe code is sound.
unsafe extern "C" {
    /// End the process with `status` at once, running no exit handler and no destructor.
    safe fn _exit(status: std::ffi::c_int) -> !;
}

/// The exit of both paths of [`stdio::serve`]: end the process with `code` at once, running no
/// JavaScript and no teardown, so the status is the one given.
fn hard_exit(code: i32) -> ! {
    _exit(code)
}
