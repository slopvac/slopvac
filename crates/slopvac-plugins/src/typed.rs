//! Typed decode of a parsed message: a struct must be a JSON object, not a positional array.
//!
//! The decoder is `slopvac_plugin::from_value`, the one copy the SDKs share. serde derive also
//! reads a struct from a sequence, its fields in order, so `[1, 2]` decodes as a `Span`; the
//! protocol gives every message shape `type: object` (plugin-protocol.md section 9), so the host
//! decodes through it.
//!
//! The check covers each struct that serde asks the deserializer for: the top value, a field,
//! a list element, an `Option` and an externally tagged enum variant. It does not cover a struct
//! inside an `#[serde(untagged)]` enum or behind `#[serde(flatten)]`: serde buffers that value
//! and decodes it with its own deserializer, which reads the positional form. No type the host
//! decodes through here holds a struct on either path. The one untagged enum, `Claims` of
//! `HookDecl` (the core's `protocol.rs`), holds a list of strings or an ignored value, and the one flattened
//! field, `FindingsDocument::document` (the core's `hooks.rs`), is on a type the host only serializes.

pub(crate) use slopvac_plugin::from_value;
