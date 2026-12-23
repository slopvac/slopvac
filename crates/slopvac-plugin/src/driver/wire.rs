//! What the driver writes: responses, error objects and their wire text.
//!
//! Protocol message text is a wire constant and exempt from the message registry
//! (docs/engineering.md). Messages are not an interface: the host branches on the code.

use serde::Serialize;

use crate::codes::{
    BINARY_ENCRYPTED, BINARY_INPUT_DECLINED, DOCUMENT_INVALID, EXTRACT_BUDGET, EXTRACT_MALFORMED,
    INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST, MESSAGE_TOO_LARGE, METHOD_NOT_FOUND,
    NOT_INITIALIZED, OFFLINE, PARSE_ERROR, PROTOCOL_VERSION_UNSUPPORTED, REQUEST_CANCELLED,
    REQUIRED_FEATURE_MISSING, RpcCode,
};
use crate::frame::encode_frame;
use crate::limits::REQUEST_CANCELLED_MESSAGE;
use crate::reply::is_slopvac_code;

use super::api::{BinaryBudget, BinaryError, HookError};

pub(crate) const NOT_JSON: &str = "the body is not valid JSON";
pub(crate) const NOT_A_MESSAGE: &str = "not a JSON-RPC 2.0 request";
pub(crate) const BAD_ID: &str = "invalid request id";
pub(crate) const ID_PENDING: &str = "a request with this id is pending";
pub(crate) const BEFORE_INITIALIZE: &str = "send initialize first";
pub(crate) const ALREADY_INITIALIZED: &str = "already initialized";
pub(crate) const SHUT_DOWN: &str = "the plugin is shut down";
pub(crate) const UNKNOWN_METHOD: &str = "unknown method";
pub(crate) const BAD_PARAMS: &str = "params do not match the schema";
pub(crate) const UNKNOWN_HOOK: &str = "unknown hook id";
pub(crate) const NO_COMMON_VERSION: &str = "no common protocol version";
pub(crate) const FEATURE_MISSING: &str = "the host lacks a required feature";
pub(crate) const OFFLINE_MODE: &str = "offline mode is on";
pub(crate) const HOOK_FAILED: &str = "the hook failed";
pub(crate) const OUTPUT_INVALID: &str = "the hook produced invalid output";
pub(crate) const TOO_LARGE: &str = "the reply exceeds maxMessageBytes";
pub(crate) const UNKNOWN_FORMAT: &str = "the extractor does not know this format";
pub(crate) const VARIANT_UNSUPPORTED: &str = "the extractor does not read this variant";
pub(crate) const ENCRYPTED: &str = "the container is encrypted";
pub(crate) const MALFORMED: &str = "the bytes break the format";
pub(crate) const BUDGET: &str = "the extractor hit a limit";

/// The supported protocol range of a `protocol-version-unsupported` error.
#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct Range {
    pub(crate) min: u64,
    pub(crate) max: u64,
}

/// The members of `error.data` beyond `slopvac_code`.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub(crate) enum Extra {
    None {},
    Supported {
        supported: Range,
    },
    Feature {
        feature: String,
    },
    Reason {
        reason: &'static str,
    },
    Budget {
        budget: BinaryBudget,
        limit: u64,
    },
    /// A plugin error's own members, `slopvac_code` removed.
    Fields(serde_json::Map<String, serde_json::Value>),
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ErrorData {
    slopvac_code: String,
    #[serde(flatten)]
    extra: Extra,
}

/// A JSON-RPC error object with `data.slopvac_code`.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ErrorObject {
    code: i64,
    message: String,
    data: ErrorData,
}

impl ErrorObject {
    pub(crate) fn new(code: RpcCode, message: &str) -> Self {
        Self::with(code, message, Extra::None {})
    }

    pub(crate) fn with(code: RpcCode, message: &str, extra: Extra) -> Self {
        Self {
            code: code.number,
            message: message.to_owned(),
            data: ErrorData {
                slopvac_code: code.name.to_owned(),
                extra,
            },
        }
    }

    pub(crate) fn parse() -> Self {
        Self::new(PARSE_ERROR, NOT_JSON)
    }
    pub(crate) fn invalid_request(message: &str) -> Self {
        Self::new(INVALID_REQUEST, message)
    }
    pub(crate) fn method_not_found() -> Self {
        Self::new(METHOD_NOT_FOUND, UNKNOWN_METHOD)
    }
    pub(crate) fn invalid_params(message: &str) -> Self {
        Self::new(INVALID_PARAMS, message)
    }
    pub(crate) fn not_initialized() -> Self {
        Self::new(NOT_INITIALIZED, BEFORE_INITIALIZE)
    }
    pub(crate) fn internal(message: &str) -> Self {
        Self::new(INTERNAL_ERROR, message)
    }
    pub(crate) fn cancelled() -> Self {
        Self::new(REQUEST_CANCELLED, REQUEST_CANCELLED_MESSAGE)
    }
    pub(crate) fn offline() -> Self {
        Self::new(OFFLINE, OFFLINE_MODE)
    }
    pub(crate) fn too_large() -> Self {
        Self::new(MESSAGE_TOO_LARGE, TOO_LARGE)
    }
    pub(crate) fn version(range: Range) -> Self {
        Self::with(
            PROTOCOL_VERSION_UNSUPPORTED,
            NO_COMMON_VERSION,
            Extra::Supported { supported: range },
        )
    }
    pub(crate) fn feature(name: &str) -> Self {
        Self::with(
            REQUIRED_FEATURE_MISSING,
            FEATURE_MISSING,
            Extra::Feature {
                feature: name.to_owned(),
            },
        )
    }
    pub(crate) fn unknown_format() -> Self {
        Self::with(
            BINARY_INPUT_DECLINED,
            UNKNOWN_FORMAT,
            Extra::Reason {
                reason: "unknown-format",
            },
        )
    }

    /// The per-entry or request error of a handler's [`HookError`]. `None` for a cancel.
    pub(crate) fn of_hook(err: &HookError) -> Option<Self> {
        match err {
            HookError::DocumentInvalid { message } => Some(Self::new(DOCUMENT_INVALID, message)),
            HookError::Plugin {
                code,
                slopvac_code,
                message,
                data,
            } => Some(
                if (-32099..=-32050).contains(code) && is_slopvac_code(slopvac_code) {
                    let mut fields = data.clone();
                    fields.remove("slopvac_code");
                    Self {
                        code: *code,
                        message: message.clone(),
                        data: ErrorData {
                            slopvac_code: slopvac_code.clone(),
                            extra: Extra::Fields(fields),
                        },
                    }
                } else {
                    Self::internal(HOOK_FAILED)
                },
            ),
            HookError::Cancelled => None,
        }
    }

    /// The per-document error of a binary extractor's [`BinaryError`]. `None` for a cancel.
    pub(crate) fn of_binary(err: &BinaryError) -> Option<Self> {
        Some(match err {
            BinaryError::VariantUnsupported => Self::with(
                BINARY_INPUT_DECLINED,
                VARIANT_UNSUPPORTED,
                Extra::Reason {
                    reason: "variant-unsupported",
                },
            ),
            BinaryError::Encrypted => Self::new(BINARY_ENCRYPTED, ENCRYPTED),
            BinaryError::Malformed => Self::new(EXTRACT_MALFORMED, MALFORMED),
            BinaryError::Budget { budget, limit } => Self::budget(*budget, *limit),
            BinaryError::Failed => Self::internal(HOOK_FAILED),
            BinaryError::Cancelled => return None,
        })
    }

    pub(crate) fn budget(budget: BinaryBudget, limit: u64) -> Self {
        Self::with(EXTRACT_BUDGET, BUDGET, Extra::Budget { budget, limit })
    }
}

#[derive(Serialize)]
struct Success<'a, T: Serialize> {
    jsonrpc: &'static str,
    id: u64,
    result: &'a T,
}

#[derive(Serialize)]
struct Failure<'a> {
    jsonrpc: &'static str,
    id: Option<u64>,
    error: &'a ErrorObject,
}

/// The body of a success response.
pub(crate) fn success_body<T: Serialize>(
    id: u64,
    result: &T,
) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(&Success {
        jsonrpc: "2.0",
        id,
        result,
    })
}

/// The frame of an error response. `id` is `None` when the request had no readable id.
pub(crate) fn error_frame(id: Option<u64>, error: &ErrorObject) -> Vec<u8> {
    #[expect(
        clippy::expect_used,
        reason = "the error structs hold only strings and integers, which serialize into memory without fail"
    )]
    let body = serde_json::to_vec(&Failure {
        jsonrpc: "2.0",
        id,
        error,
    })
    .expect("an error object serializes");
    encode_frame(&body)
}

/// One result entry for a document or an item: the id the driver echoes, and either the
/// handler's members or the entry's error.
#[derive(Debug, Serialize)]
pub(crate) struct Entry<K: Serialize, T: Serialize> {
    #[serde(flatten)]
    pub(crate) key: K,
    #[serde(flatten)]
    pub(crate) body: EntryBody<T>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum EntryBody<T: Serialize> {
    Ok(T),
    Err { error: ErrorObject },
}

#[derive(Debug, Serialize)]
pub(crate) struct DocKey {
    pub(crate) document: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct ItemKey {
    pub(crate) item: String,
}

/// `{"results": [...]}`, the result of every batched hook.
#[derive(Debug, Serialize)]
pub(crate) struct Results<E: Serialize> {
    pub(crate) results: Vec<E>,
}
