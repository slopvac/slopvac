//! Limits and wire constants that both sides of the connection read (plugin-protocol.md
//! sections 2.2, 5.5, 6.1 and 10).

/// Largest request id. The host counts up from 1 and never wraps (section 6.1).
pub const MAX_REQUEST_ID: u64 = (1 << 53) - 1;
/// The body limit before `initialize` completes (section 2.2).
pub const PRE_INIT_MAX_BODY: usize = 1 << 20;
/// The default `maxMessageBytes`, 16 MiB (section 2.2).
pub const DEFAULT_MAX_MESSAGE_BYTES: u64 = 16 * 1024 * 1024;
/// The floor of `maxMessageBytes`, 64 KiB (section 2.2).
pub const MIN_MESSAGE_BYTES: u64 = 65_536;
/// The host's ceiling on a plugin's `maxInFlight` (section 6.1).
pub const MAX_IN_FLIGHT_CEILING: usize = 16;
/// Most edits a fixer may return for one document (threat model section 5.5).
pub const MAX_EDITS_PER_DOCUMENT: usize = 1000;
/// Hard ceiling on inserted bytes per document.
pub const MAX_INSERTED_BYTES: usize = 1 << 20;

/// The `message` of a `request-cancelled` answer. Protocol message text is a wire constant,
/// so it comes from here and not from a message registry.
pub const REQUEST_CANCELLED_MESSAGE: &str = "request cancelled";
