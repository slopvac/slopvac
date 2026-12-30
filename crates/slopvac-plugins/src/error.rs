//! Plugin host errors and their stable `slopvac_code` strings.

use thiserror::Error;

use crate::error_codes::rpc_code_name;
use crate::lock::PluginId;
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

    /// The same error with everything the plugin wrote replaced: the message is the withholding
    /// marker, and `plugin_code` and `data` are empty. The numeric code, and with it
    /// [`RpcError::code_name`], stays.
    #[must_use]
    pub(crate) fn withheld(self) -> Self {
        Self {
            code: self.code,
            message: messages::plugin_text_withheld(),
            plugin_code: String::new(),
            data: serde_json::Value::Null,
        }
    }
}

/// A value that the host refused, and where it sits.
///
/// `pointer` is a JSON Pointer (RFC 6901) to the offending value: relative to the result for a
/// result that breaks its shape, and relative to the message for a message that breaks the
/// protocol. It is empty for the whole value. A missing field points at the object that lacks
/// it, as a JSON Schema validator reports the instance location of `required`. `reason` is
/// text for people and not an interface; the pointer is the part a caller may compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// Why, in words. Not an interface.
    pub reason: String,
    /// Where: a JSON Pointer to the refused value, or empty for the whole value.
    pub pointer: String,
}

impl Refusal {
    /// A refusal of the whole value.
    #[must_use]
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            pointer: String::new(),
        }
    }

    /// The same refusal, of the value at `pointer`.
    #[must_use]
    pub fn at(mut self, pointer: impl Into<String>) -> Self {
        self.pointer = pointer.into();
        self
    }

    /// The same refusal, seen from the value that holds the refused one at `prefix`.
    #[must_use]
    pub fn under(mut self, prefix: &str) -> Self {
        self.pointer.insert_str(0, prefix);
        self
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

impl From<String> for Refusal {
    fn from(reason: String) -> Self {
        Self::new(reason)
    }
}

impl From<&str> for Refusal {
    fn from(reason: &str) -> Self {
        Self::new(reason)
    }
}

/// The plugin that a [`PluginError::Untrusted`] refusal names: the label its explanation shows,
/// and the id that its trust command names. Only a plugin that the config lists gets the command,
/// so a refusal never asks the user to trust a plugin they did not ask for, such as one that a
/// listed plugin requires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustTarget {
    label: String,
    command_id: Option<PluginId>,
}

impl TrustTarget {
    /// A refusal of the plugin shown as `label`, such as `name (sha256:...)`, with no trust
    /// command.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            command_id: None,
        }
    }

    /// The refusal with the trust command for `id`, the id of a plugin that the config lists.
    #[must_use]
    pub fn with_command(mut self, id: PluginId) -> Self {
        self.command_id = Some(id);
        self
    }

    /// The label that the explanation shows, unescaped.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The id that the trust command names, when the config lists the plugin.
    #[must_use]
    pub const fn command_id(&self) -> Option<&PluginId> {
        self.command_id.as_ref()
    }
}

impl From<String> for TrustTarget {
    fn from(label: String) -> Self {
        Self::new(label)
    }
}

impl From<&str> for TrustTarget {
    fn from(label: &str) -> Self {
        Self::new(label)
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
    #[error("{}", messages::untrusted(.0.label(), .0.command_id()))]
    Untrusted(TrustTarget),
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
    /// The plugin's lock entry differs from the one the run checked before it linted, because the lock changed in between. A lock that no longer holds the entry, or holds it as a data plugin, counts as changed.
    #[error("{}", messages::lock_changed(.0))]
    LockChanged(String),
    /// The trust hash of the prepared launch differs from the one the run checked before it linted. The program, its arguments, the managed environment, the tree location, `PATH` or a committed environment variable changed in between.
    #[error("{}", messages::launch_changed(.0))]
    LaunchChanged(String),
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
    ///
    /// Its refusal carries the JSON Pointer of the offending value in the message when the
    /// message broke a rule the strict reader or the envelope check names, and is empty for a
    /// failure of the stream as a whole.
    #[error("{}", messages::protocol_violation(&.0.reason))]
    ProtocolViolation(Refusal),
    /// A result does not match its schema or breaks a rule such as span bounds. The refusal
    /// carries the JSON Pointer of the offending value, relative to the result; for a malformed
    /// `error` object it is relative to the message (see [`PluginError::pointer`]).
    #[error("{}", messages::output_invalid(&.0.reason))]
    OutputInvalid(Refusal),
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
    /// The JSON Pointer of the value that a [`PluginError::OutputInvalid`] refused, relative to
    /// the result, or that a [`PluginError::ProtocolViolation`] refused, relative to the message;
    /// `None` for every other error.
    ///
    /// One [`PluginError::OutputInvalid`] is relative to the message instead: a reply that
    /// carries an `error` object has no result, so a refusal of that object, such as
    /// `/error/code` for a code that is not a number, starts at `/error`.
    #[must_use]
    pub fn pointer(&self) -> Option<&str> {
        match self {
            Self::OutputInvalid(r) | Self::ProtocolViolation(r) => Some(&r.pointer),
            _ => None,
        }
    }

    /// The same error, seen from the value that holds the refused one at `prefix`: an
    /// [`PluginError::OutputInvalid`] gets `prefix` in front of its pointer, and every other
    /// error is returned as it is.
    #[must_use]
    pub fn under(self, prefix: &str) -> Self {
        match self {
            Self::OutputInvalid(r) => Self::OutputInvalid(r.under(prefix)),
            other => other,
        }
    }

    /// The same error with the text that the plugin can have written replaced by the withholding
    /// marker, for a plugin that receives environment variables (config.md, section 1.3.1). The
    /// variant, and with it [`PluginError::slopvac_code`], stays; a refusal's pointer, which can
    /// name a key that the plugin chose, is empty. Every error that [`PluginError::text_is_host_only`] calls host-only is returned
    /// as it is, and so is a [`PluginError::ProtocolViolation`], whose reason the host withholds
    /// when it records a refusal of the plugin's own output.
    #[must_use]
    pub(crate) fn withheld(self) -> Self {
        let marker = messages::plugin_text_withheld;
        // A pointer can name a key that the plugin chose, so it goes too.
        let refusal = |_: Refusal| Refusal::new(marker());
        match self {
            Self::Exited {
                plugin,
                status,
                stderr,
            } => Self::Exited {
                plugin,
                status,
                stderr: if stderr.is_empty() {
                    stderr
                } else {
                    messages::stderr_withheld()
                },
            },
            // The host writes every reason of a protocol violation itself; one that quotes the
            // plugin's output is withheld where the host records it, before any caller sees it.
            Self::ProtocolViolation(r) => Self::ProtocolViolation(r),
            Self::OutputInvalid(r) => Self::OutputInvalid(refusal(r)),
            Self::DeclarationMismatch(_) => Self::DeclarationMismatch(marker()),
            Self::ProtocolVersionUnsupported { host, .. } => Self::ProtocolVersionUnsupported {
                host,
                plugin: marker(),
            },
            Self::RequiredFeatureMissing(_) => Self::RequiredFeatureMissing(marker()),
            Self::Rpc(e) => Self::Rpc(e.withheld()),
            // Listed one by one, so a new variant must say whether its text is the host's.
            host_only @ (Self::Untrusted(_)
            | Self::TrustKeyMissing(_)
            | Self::TrustKeyMismatch(_)
            | Self::TrustKeyUnusable(_)
            | Self::HashMismatch(_)
            | Self::LockChanged(_)
            | Self::LaunchChanged(_)
            | Self::Timeout { .. }
            | Self::SpawnFailed(_)
            | Self::LauncherNotInstalled
            | Self::RequestIdExhausted
            | Self::Offline(_)
            | Self::Cancelled
            | Self::MessageTooLarge(_)
            | Self::Usage(_)
            | Self::Encode(_)) => host_only,
        }
    }

    /// The stable code for diagnostics and reports.
    #[must_use]
    pub fn slopvac_code(&self) -> &'static str {
        match self {
            Self::Untrusted(_) => "plugin-untrusted",
            Self::TrustKeyMissing(_) => "trust-key-missing",
            Self::TrustKeyMismatch(_) => "trust-key-mismatch",
            Self::TrustKeyUnusable(_) => "trust-key-unusable",
            Self::HashMismatch(_) => "plugin-hash-mismatch",
            Self::LockChanged(_) => "plugin-lock-changed",
            Self::LaunchChanged(_) => "plugin-launch-changed",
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
            | Self::LockChanged(_)
            | Self::LaunchChanged(_)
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

impl CompleteError {
    /// The same error at the same stage, with [`PluginError::withheld`] applied.
    #[must_use]
    pub(crate) fn withheld(self) -> Self {
        match self {
            Self::Refused(e) => Self::Refused(e.withheld()),
            Self::Host(e) => Self::Host(e.withheld()),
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
