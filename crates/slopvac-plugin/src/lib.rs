//! The slopvac plugin protocol core: the protocol rules the host uses now and the plugin SDKs
//! are to share.
//!
//! The core is the part of `docs/contract/plugin-protocol.md` that both sides of the wire need:
//! the bounded Content-Length frame codec, the strict JSON reader with its out-of-range number
//! side-channel ([`Overflow`]), the typed object-only decode, the JSON-RPC envelope, the checks
//! every reply shares, the shared limits and the in-flight table with the cancel rules of
//! section 6. It owns no thread, no descriptor and no prose: each error is a typed value that
//! the caller renders. It depends only on `serde`, `serde_json` and `thiserror`, and has no
//! `unsafe`.
//!
//! The default `driver` feature is empty for now: it reserves the gate for the stdin and stdout
//! driver and the hook trait API for plugin authors, which bead `slopvac-8l4.9.216.3` adds.
//! Enabling it builds no driver yet. The host depends on this crate with
//! `default-features = false`, and `slopvac-plugins/tests/core_driver_edge.rs` checks that the
//! features Cargo resolves for this crate in the `slopvac` binary's normal and build graph are
//! empty.

mod codes;
mod frame;
mod in_flight;
mod limits;
mod reply;
mod strict;
mod typed;

pub use codes::{
    BINARY_ENCRYPTED, BINARY_INPUT_DECLINED, DOCUMENT_INVALID, EXTRACT_BUDGET, EXTRACT_MALFORMED,
    INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST, MESSAGE_TOO_LARGE, METHOD_NOT_FOUND,
    NOT_INITIALIZED, OFFLINE, PARSE_ERROR, PROTOCOL_VERSION_UNSUPPORTED, REQUEST_CANCELLED,
    REQUIRED_FEATURE_MISSING, RPC_CODES, RpcCode, rpc_code_name,
};
pub use frame::{
    FrameError, FramingError, MAX_HEADER_LINE, MAX_HEADER_LINES, encode_frame, frame_header,
    read_frame, read_frame_with, write_frame,
};
pub use in_flight::{
    Cancel, CancelledData, CancelledError, CancelledResponse, HostFault, InFlight,
    MAX_CANCELLED_RUNNING, Refusal, Ticket,
};
pub use limits::{
    DEFAULT_MAX_MESSAGE_BYTES, MAX_EDITS_PER_DOCUMENT, MAX_IN_FLIGHT_CEILING, MAX_INSERTED_BYTES,
    MAX_REQUEST_ID, MIN_MESSAGE_BYTES, PRE_INIT_MAX_BODY, REQUEST_CANCELLED_MESSAGE,
};
pub use reply::{
    Envelope, EnvelopeError, ReplyBody, ReplyError, Span, WireError, checked, is_kebab,
    match_entries, parse_error_object, read_envelope,
};
pub use strict::{
    MAX_DEPTH, MAX_SAFE_INTEGER, Overflow, StrictError, StrictRule, parse as parse_strict,
    parse_wire,
};
pub use typed::from_value;
