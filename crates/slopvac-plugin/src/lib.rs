//! The slopvac plugin protocol core: the protocol rules the host uses now and the plugin SDKs
//! are to share.
//!
//! The core is the part of `docs/contract/plugin-protocol.md` that both sides of the wire need:
//! the bounded Content-Length frame codec, the strict JSON reader with its out-of-range number
//! side-channel ([`Overflow`]), the typed object-only decode, the JSON-RPC envelope, the checks
//! every reply shares, the hook wire types with their per-hook validators ([`hooks`]), the
//! binary extractor contract ([`binary`]), the lifecycle names ([`protocol`]), the
//! shared limits and the in-flight table with the cancel rules of section 6. It owns no
//! thread, no descriptor and no prose: each error is a typed value that the caller renders. It
//! depends on no other slopvac crate, and has no `unsafe`. The optional `schema` feature
//! derives the JSON Schema of the wire types with `schemars`.
//!
//! # The Rust plugin SDK
//!
//! The default `driver` feature adds the plugin side: one trait per hook kind ([`Tagger`],
//! [`Extractor`], [`Fixer`], [`Scorer`], [`Reporter`], [`Provider`], [`Recipe`] and
//! [`BinaryExtractor`]), the [`Plugin`] builder that registers them, and the threaded driver
//! behind [`Plugin::run`] that owns the process's stdin and stdout. The driver uses std threads
//! and no async runtime. The `examples` directory holds one small plugin per hook kind; build
//! one with `cargo build -p slopvac-plugin --example tagger`.
//!
//! The host depends on this crate with `default-features = false` and the `schema` feature, and
//! `slopvac-plugins/tests/core_driver_edge.rs` checks that `schema` is the only feature Cargo
//! resolves for this crate in the `slopvac` binary's normal and build graph.

pub mod binary;
mod codes;
#[cfg(feature = "driver")]
mod driver;
mod frame;
pub mod hooks;
mod in_flight;
mod limits;
mod output_rule;
pub mod protocol;
mod reply;
#[cfg(feature = "schema")]
pub mod schema;
mod strict;
mod typed;

pub use codes::{
    BINARY_ENCRYPTED, BINARY_INPUT_DECLINED, DOCUMENT_INVALID, EXTRACT_BUDGET, EXTRACT_MALFORMED,
    INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST, MESSAGE_TOO_LARGE, METHOD_NOT_FOUND,
    NOT_INITIALIZED, OFFLINE, PARSE_ERROR, PROTOCOL_VERSION_UNSUPPORTED, REQUEST_CANCELLED,
    REQUIRED_FEATURE_MISSING, RPC_CODES, RpcCode, rpc_code_name,
};
#[cfg(all(feature = "driver", unix))]
pub use driver::take_stdout;
#[cfg(feature = "driver")]
pub use driver::{
    BinaryBudget, BinaryDocument, BinaryError, BinaryExtractor, BinaryOutcome, BinarySegment,
    BinaryUnsupported, Completion, Context, Document, Edit, Extractor, Finding, Fixer, HookError,
    Item, Plugin, Provider, Recipe, RecipeAction, RecipeFile, Rendered, Reporter, Scorer, Segment,
    SegmentKind, SetupError, Tag, Tagger, Task,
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
pub use output_rule::OutputRule;
pub use reply::{
    Envelope, EnvelopeError, ReplyBody, ReplyError, Span, WireError, checked, is_kebab,
    match_entries, parse_error_object, read_envelope,
};
pub use strict::{
    MAX_DEPTH, MAX_SAFE_INTEGER, Overflow, StrictError, StrictRule, parse as parse_strict,
    parse_wire,
};
pub use typed::{DecodeError, from_value, from_value_at};
