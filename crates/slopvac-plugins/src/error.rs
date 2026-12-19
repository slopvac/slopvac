//! Plugin host errors and their stable `slopvac_code` strings.

use thiserror::Error;

use crate::error_codes::rpc_code_name;
use crate::messages::host as messages;
use crate::process::Teardown;

/// A JSON-RPC error object sent by a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    /// Numeric JSON-RPC code.
    pub code: i64,
    /// Human-readable message. Not an interface.
    pub message: String,
    /// The kebab-case `data.slopvac_code` the plugin sent. Untrusted detail: it
    /// is never the reported code. Use [`RpcError::code_name`].
    pub plugin_code: String,
    /// The `data` object, or null.
    pub data: serde_json::Value,
}

impl RpcError {
    /// The code the host reports, chosen by the numeric code alone
    /// (plugin-protocol.md section 10). The plugin's own `slopvac_code` never
    /// decides it. A code the contract does not define, including the plugin's
    /// own range -32050 to -32099, is `internal-error`.
    #[must_use]
    pub fn code_name(&self) -> &'static str {
        rpc_code_name(self.code)
    }
}

/// Everything that can go wrong when a host talks to a plugin.
///
/// Each variant maps to a `slopvac_code` from plugin-protocol.md section 10.
/// Any plugin failure makes the affected run exit 2.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum PluginError {
    /// The content hash has no recorded trust.
    #[error("{}", messages::untrusted(.0))]
    Untrusted(String),
    /// Trust records exist but the key they were made under is gone. The run exits 2.
    #[error("{}", messages::trust_key_missing(.0))]
    TrustKeyMissing(String),
    /// The trust records were made under another key than the store's. The run exits 2.
    #[error("{}", messages::trust_key_mismatch(.0))]
    TrustKeyMismatch(String),
    /// The trust key file is not private to the user or does not hold a key. The run exits 2.
    #[error("{}", messages::trust_key_unusable(.0))]
    TrustKeyUnusable(String),
    /// The installed tree hash, which covers paths and executable flags, differs from the hash that trust recorded. The same code covers a tree snapshot or verification that does not succeed (an unreadable root or directory, or a refused entry), a mismatched launch directory, and a failed managed Python environment check.
    #[error("{}", messages::hash_mismatch(.0))]
    HashMismatch(String),
    /// A timer in section 6.3 expired.
    #[error("{}", messages::timeout(.plugin, .what))]
    Timeout {
        /// Plugin name.
        plugin: String,
        /// Which timer expired.
        what: String,
    },
    /// The process ended with requests pending.
    #[error("{}", messages::exited(.plugin, .status, .stderr))]
    Exited {
        /// Plugin name.
        plugin: String,
        /// Exit status description.
        status: String,
        /// Raw stderr tail, with a leading newline, or empty. `Display` escapes it.
        stderr: String,
    },
    /// A framing error, a limit breach or a duplicate key.
    #[error("{}", messages::protocol_violation(.0))]
    ProtocolViolation(String),
    /// A result does not match its schema or breaks a rule such as span bounds.
    #[error("{}", messages::output_invalid(.0))]
    OutputInvalid(String),
    /// The program did not start.
    #[error("{}", messages::spawn_failed(.0))]
    SpawnFailed(String),
    /// The running program never called
    /// [`launch::intercept`](crate::launch::intercept), so the host cannot
    /// start the launcher. Nothing was spawned.
    #[error("{}", messages::launcher_not_installed())]
    LauncherNotInstalled,
    /// The reply disagrees with the hashed manifest.
    #[error("{}", messages::declaration_mismatch(.0))]
    DeclarationMismatch(String),
    /// The request counter reached 2^53-1.
    #[error("{}", messages::request_id_exhausted())]
    RequestIdExhausted,
    /// No common protocol version.
    #[error("{}", messages::protocol_version_unsupported(.host, .plugin))]
    ProtocolVersionUnsupported {
        /// Host range, for example `1..=1`.
        host: String,
        /// Plugin range as reported, or the picked version.
        plugin: String,
    },
    /// The host lacks a feature the plugin requires.
    #[error("{}", messages::required_feature_missing(.0))]
    RequiredFeatureMissing(String),
    /// The plugin needs the network and offline mode is on.
    #[error("{}", messages::offline(.0))]
    Offline(String),
    /// The plugin answered a request with an error object.
    #[error("{}", messages::rpc(.0))]
    Rpc(RpcError),
    /// The host cancelled the request and discarded the answer.
    #[error("{}", messages::request_cancelled())]
    Cancelled,
    /// The hook or document does not fit a message and cannot be split.
    #[error("{}", messages::message_too_large(.0))]
    MessageTooLarge(String),
    /// The host refused a program file, an environment variable name, or an empty or relative PATH before spawn, or the caller used the plugin wrongly.
    #[error("{}", messages::plugin_usage(.0))]
    Usage(String),
    /// A message the host built could not be encoded.
    #[error("{}", messages::plugin_usage(&.0.to_string()))]
    Encode(#[source] EncodeCause),
}

/// Why the encoder failed, and nothing else.
///
/// The `serde_json` error can quote text that a serializer gave it, and the messages the host
/// encodes hold document text. The cause keeps the category and the position only, the same
/// scrub as the manifest errors (docs/engineering.md, approved departures), so the error chain
/// carries no document text (policies section 1.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("{}", messages::encode_cause(&format!("{:?}", .category), *.line, *.column))]
pub struct EncodeCause {
    /// What kind of failure it was.
    pub category: serde_json::error::Category,
    /// One-based line, or 0 when the failure has no position.
    pub line: usize,
    /// One-based column, or 0 when the failure has no position.
    pub column: usize,
}

impl From<&serde_json::Error> for EncodeCause {
    fn from(e: &serde_json::Error) -> Self {
        Self {
            category: e.classify(),
            line: e.line(),
            column: e.column(),
        }
    }
}

impl PluginError {
    /// The stable code for diagnostics and reports.
    #[must_use]
    pub fn slopvac_code(&self) -> &'static str {
        match self {
            Self::Untrusted(_) => "plugin-untrusted",
            Self::TrustKeyMissing(_) => "trust-key-missing",
            Self::TrustKeyMismatch(_) => "trust-key-mismatch",
            Self::TrustKeyUnusable(_) => "trust-key-unusable",
            Self::HashMismatch(_) => "plugin-hash-mismatch",
            Self::Timeout { .. } => "plugin-timeout",
            Self::Exited { .. } => "plugin-exited",
            Self::ProtocolViolation(_) => "plugin-protocol-violation",
            Self::OutputInvalid(_) => "plugin-output-invalid",
            Self::SpawnFailed(_) => "plugin-spawn-failed",
            Self::LauncherNotInstalled => "launcher-not-installed",
            Self::DeclarationMismatch(_) => "plugin-declaration-mismatch",
            Self::RequestIdExhausted => "request-id-exhausted",
            Self::ProtocolVersionUnsupported { .. } => "protocol-version-unsupported",
            Self::RequiredFeatureMissing(_) => "required-feature-missing",
            Self::Offline(_) => "offline-network-needed",
            Self::Rpc(e) => e.code_name(),
            Self::Cancelled => "request-cancelled",
            Self::MessageTooLarge(_) => "message-too-large",
            Self::Usage(_) | Self::Encode(_) => "plugin-usage",
        }
    }

    /// Whether the text holds only what the host wrote. It is false for a failure whose text can
    /// carry what the plugin sent: an error answer, the standard error tail of an exit, a framing
    /// or schema failure, a declaration or a feature that the plugin named, and the versions it
    /// reported. A caller that shows such a failure to the user shows its code and withholds the
    /// text, because the plugin's text can quote the document (policies.md section 1.7).
    #[must_use]
    pub fn text_is_host_only(&self) -> bool {
        match self {
            Self::Untrusted(_)
            | Self::TrustKeyMissing(_)
            | Self::TrustKeyMismatch(_)
            | Self::TrustKeyUnusable(_)
            | Self::HashMismatch(_)
            | Self::Timeout { .. }
            | Self::SpawnFailed(_)
            | Self::LauncherNotInstalled
            | Self::RequestIdExhausted
            | Self::Offline(_)
            | Self::Cancelled
            | Self::MessageTooLarge(_)
            | Self::Usage(_)
            | Self::Encode(_) => true,
            Self::Exited { .. }
            | Self::ProtocolViolation(_)
            | Self::OutputInvalid(_)
            | Self::DeclarationMismatch(_)
            | Self::ProtocolVersionUnsupported { .. }
            | Self::RequiredFeatureMissing(_)
            | Self::Rpc(_) => false,
        }
    }
}

/// Why a `provider/complete` call gave no result that the host accepts, split by stage.
///
/// plugin-protocol.md section 5.3 lets `slopvac review` report a refused provider result under
/// its own code, so the caller must know which stage failed. Both variants hold the error that
/// every other caller sees; neither changes its code or its text.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum CompleteError {
    /// A response arrived and the host refused its result: the result breaks the schema, an
    /// item is missing, extra or repeated, or an entry without `error` has no `text` or no
    /// `model`. The error is the `plugin-output-invalid` that the generic check reports.
    #[error(transparent)]
    Refused(PluginError),
    /// Any other failure, with its own host code: the start, the handshake, the framing, the
    /// process, a timer, an error answer to the whole request, or a malformed error object in
    /// an entry.
    #[error(transparent)]
    Host(PluginError),
}

impl From<CompleteError> for PluginError {
    fn from(e: CompleteError) -> Self {
        match e {
            CompleteError::Refused(e) | CompleteError::Host(e) => e,
        }
    }
}

/// Why [`Plugin::start`](crate::Plugin::start) failed, and what the teardown
/// of the process it started left undone.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
#[error("{error}")]
pub struct StartError {
    /// What went wrong.
    pub error: PluginError,
    /// What the teardowns left undone. Complete when no process started.
    pub teardown: Teardown,
}

/// An `io` error with only the kind and the raw OS code of `e`.
///
/// A `tempfile` error names the directory it failed in, and a per-user store sits outside every
/// project, so the trust and Python environment stores keep no `io` error as it came (policies
/// section 1.7). The scrubbed error's `Display` names no path.
///
/// `tempfile` 3 wraps a creation failure in an error of its own that carries the path and does not
/// expose the underlying `io` error, so a creation failure keeps its kind only: its raw OS code is
/// lost. A write keeps its code when it goes through [`write_temp`].
pub(crate) fn scrub_io(e: &std::io::Error) -> std::io::Error {
    e.raw_os_error().map_or_else(
        || std::io::Error::from(e.kind()),
        std::io::Error::from_raw_os_error,
    )
}

/// Write all of `bytes` to the file of `tmp`. The write goes to the file itself, not through the
/// `Write` impl of `NamedTempFile`, which wraps a failure in an error that carries the path and
/// drops the raw OS code. The error this returns is the operating system's own, with its code.
pub(crate) fn write_temp(tmp: &mut tempfile::NamedTempFile, bytes: &[u8]) -> std::io::Result<()> {
    std::io::Write::write_all(tmp.as_file_mut(), bytes)
}

#[cfg(all(test, unix))]
mod tests {
    use super::{scrub_io, write_temp};

    /// A write that fails keeps its OS code through [`write_temp`] and [`scrub_io`], and the
    /// scrubbed error names no path. The same write through the `Write` impl of `NamedTempFile`
    /// loses the code, which is why the stores do not use it.
    #[test]
    fn a_failed_temp_write_keeps_its_os_code_and_names_no_path() {
        let dir = tempfile::tempdir().unwrap();
        let (_, path) = tempfile::NamedTempFile::new_in(dir.path())
            .unwrap()
            .into_parts();
        // Opened read-only, so every write fails with EBADF.
        let read_only = std::fs::File::open(&path).unwrap();
        let mut tmp = tempfile::NamedTempFile::from_parts(read_only, path);
        let badf = rustix::io::Errno::BADF.raw_os_error();

        let err = write_temp(&mut tmp, b"x").unwrap_err();
        let scrubbed = scrub_io(&err);

        assert_eq!(scrubbed.raw_os_error(), Some(badf));
        let shown = scrubbed.to_string();
        let dir_text = dir.path().to_str().unwrap();
        assert!(!shown.contains(dir_text), "{shown}");
        let wrapped = std::io::Write::write_all(&mut tmp, b"x").unwrap_err();
        assert_eq!(wrapped.raw_os_error(), None, "tempfile now keeps the code");
        assert!(wrapped.to_string().contains(dir_text));
    }
}
