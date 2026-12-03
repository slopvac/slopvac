//! The stable codes this crate hands to the host, all from the plugin protocol's code table
//! (plugin-protocol.md section 10). A test checks each one against the generated
//! `docs/reference/plugin-protocol-codes.json`.

/// -32008: an extractor declines a whole document.
pub(crate) const BINARY_INPUT_DECLINED: &str = "binary-input-declined";
/// -32009: the bytes break the format.
pub(crate) const EXTRACT_MALFORMED: &str = "extract-malformed";
/// -32010: an extractor hit a limit.
pub(crate) const EXTRACT_BUDGET: &str = "extract-budget";
/// -32011: the container is encrypted.
pub(crate) const BINARY_ENCRYPTED: &str = "binary-encrypted";
/// The `info` notice for content an extractor skipped.
pub(crate) const EXTRACT_UNSUPPORTED: &str = "extract-unsupported";
/// The validator rejects the output of a built-in extractor.
pub(crate) const EXTRACT_OUTPUT_INVALID: &str = "extract-output-invalid";
/// The validator rejects the output of a plugin.
pub(crate) const PLUGIN_OUTPUT_INVALID: &str = "plugin-output-invalid";
/// The signature and the name of a file disagree.
pub(crate) const BINARY_FORMAT_MISMATCH: &str = "binary-format-mismatch";
/// A valid container holds no embedded source.
pub(crate) const BINARY_NO_SOURCE: &str = "binary-no-source";
/// A named input that slopvac does not lint.
pub(crate) const INPUT_UNSUPPORTED: &str = "input-unsupported";

/// The JSON-RPC number of `binary-input-declined`.
pub(crate) const RPC_BINARY_INPUT_DECLINED: i64 = -32008;
/// The JSON-RPC number of `extract-malformed`.
pub(crate) const RPC_EXTRACT_MALFORMED: i64 = -32009;
/// The JSON-RPC number of `extract-budget`.
pub(crate) const RPC_EXTRACT_BUDGET: i64 = -32010;
/// The JSON-RPC number of `binary-encrypted`.
pub(crate) const RPC_BINARY_ENCRYPTED: i64 = -32011;
