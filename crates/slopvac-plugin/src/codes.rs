//! The numeric JSON-RPC codes of plugin-protocol.md section 10 and the `slopvac_code` each one
//! reports as. The host's section 10 table pairs each row with the meaning column it renders.

/// One numeric JSON-RPC code and its stable `slopvac_code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RpcCode {
    /// The numeric JSON-RPC code.
    pub number: i64,
    /// The stable `slopvac_code` the number reports as.
    pub name: &'static str,
}

/// The body is not valid JSON.
pub const PARSE_ERROR: RpcCode = RpcCode {
    number: -32700,
    name: "parse-error",
};

/// The body is not a valid message.
pub const INVALID_REQUEST: RpcCode = RpcCode {
    number: -32600,
    name: "invalid-request",
};

/// Unknown method, or an undeclared hook.
pub const METHOD_NOT_FOUND: RpcCode = RpcCode {
    number: -32601,
    name: "method-not-found",
};

/// Params do not match the schema.
pub const INVALID_PARAMS: RpcCode = RpcCode {
    number: -32602,
    name: "invalid-params",
};

/// The plugin failed.
pub const INTERNAL_ERROR: RpcCode = RpcCode {
    number: -32603,
    name: "internal-error",
};

/// No common protocol version.
pub const PROTOCOL_VERSION_UNSUPPORTED: RpcCode = RpcCode {
    number: -32001,
    name: "protocol-version-unsupported",
};

/// A required feature is missing.
pub const REQUIRED_FEATURE_MISSING: RpcCode = RpcCode {
    number: -32002,
    name: "required-feature-missing",
};

/// A request arrived before `initialize` finished.
pub const NOT_INITIALIZED: RpcCode = RpcCode {
    number: -32003,
    name: "not-initialized",
};

/// A message exceeds `maxMessageBytes`.
pub const MESSAGE_TOO_LARGE: RpcCode = RpcCode {
    number: -32004,
    name: "message-too-large",
};

/// The plugin stopped a request after a cancel.
pub const REQUEST_CANCELLED: RpcCode = RpcCode {
    number: -32005,
    name: "request-cancelled",
};

/// The plugin cannot process this document.
pub const DOCUMENT_INVALID: RpcCode = RpcCode {
    number: -32006,
    name: "document-invalid",
};

/// A provider refused the call in offline mode.
pub const OFFLINE: RpcCode = RpcCode {
    number: -32007,
    name: "offline",
};

/// A binary extractor declines the whole document.
pub const BINARY_INPUT_DECLINED: RpcCode = RpcCode {
    number: -32008,
    name: "binary-input-declined",
};

/// The bytes break the format.
pub const EXTRACT_MALFORMED: RpcCode = RpcCode {
    number: -32009,
    name: "extract-malformed",
};

/// A binary extractor hit a limit.
pub const EXTRACT_BUDGET: RpcCode = RpcCode {
    number: -32010,
    name: "extract-budget",
};

/// The container is encrypted.
pub const BINARY_ENCRYPTED: RpcCode = RpcCode {
    number: -32011,
    name: "binary-encrypted",
};

/// Every code, in the order of section 10.
pub const RPC_CODES: &[RpcCode] = &[
    PARSE_ERROR,
    INVALID_REQUEST,
    METHOD_NOT_FOUND,
    INVALID_PARAMS,
    INTERNAL_ERROR,
    PROTOCOL_VERSION_UNSUPPORTED,
    REQUIRED_FEATURE_MISSING,
    NOT_INITIALIZED,
    MESSAGE_TOO_LARGE,
    REQUEST_CANCELLED,
    DOCUMENT_INVALID,
    OFFLINE,
    BINARY_INPUT_DECLINED,
    EXTRACT_MALFORMED,
    EXTRACT_BUDGET,
    BINARY_ENCRYPTED,
];

/// The `slopvac_code` a numeric code reports as. A number section 10 does not define, the
/// plugin's own range -32050 to -32099 included, is `internal-error`: the plugin's own
/// `data.slopvac_code` never decides it.
#[must_use]
pub fn rpc_code_name(number: i64) -> &'static str {
    RPC_CODES
        .iter()
        .find(|row| row.number == number)
        .map_or(INTERNAL_ERROR.name, |row| row.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_number_and_name_is_unique_and_an_unknown_number_is_internal_error() {
        let numbers: std::collections::HashSet<_> = RPC_CODES.iter().map(|r| r.number).collect();
        let names: std::collections::HashSet<_> = RPC_CODES.iter().map(|r| r.name).collect();
        assert_eq!(
            (numbers.len(), names.len()),
            (RPC_CODES.len(), RPC_CODES.len())
        );
        assert_eq!(rpc_code_name(-32005), "request-cancelled");
        assert_eq!(rpc_code_name(-32050), "internal-error");
    }
}
