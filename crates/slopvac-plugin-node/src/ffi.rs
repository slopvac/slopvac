//! Every Node-API item of the addon. The `#[napi]` macros and the thread-safe function emit
//! `unsafe`, so this module alone allows it (docs/engineering.md, approved departures). The
//! module itself writes no `unsafe` block: everything here goes through napi-rs's safe API.
#![allow(
    unsafe_code,
    reason = "the napi-rs macros expand to unsafe Node-API calls; no hand-written unsafe here"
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

/// The JavaScript exit: it takes the exit status and calls `process.exit` with it, on the
/// JavaScript thread.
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
/// host is done it calls `exit` with status 0 after `shutdown` and 1 otherwise, and `exit`
/// ends the process from the JavaScript thread. No native thread ends the process.
///
/// # Errors
/// A config the driver refuses, or standard output that cannot be taken.
#[napi]
pub fn serve(config: String, dispatch: JsDispatch, exit: JsExit) -> napi::Result<()> {
    let config: Config =
        serde_json::from_str(&config).map_err(|e| Error::new(Status::InvalidArg, e.to_string()))?;
    let dispatch: Arc<dyn Dispatch> = Arc::new(NodeDispatch(dispatch));
    let plugin =
        plugin(&config, &dispatch).map_err(|e| Error::new(Status::InvalidArg, e.to_string()))?;
    stdio::serve(plugin, move |code| {
        // A queued call runs on the JavaScript thread once it is free. A call that fails means
        // the runtime is already ending the process, so there is nothing left to do.
        let _ = exit.call(code, ThreadsafeFunctionCallMode::Blocking);
    })
    .map_err(|e| Error::new(Status::GenericFailure, e.to_string()))
}
