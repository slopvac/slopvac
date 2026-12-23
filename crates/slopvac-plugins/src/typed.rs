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
//! field, `FindingsDocument::document` (the core's `hooks.rs`), is on a type the host only serializes. The
//! test `the_decoded_modules_add_no_untagged_enum_or_flattened_field` fails when another one
//! appears in `protocol.rs`, `hooks.rs`, `binary.rs` or the core's `hooks.rs`, `protocol.rs`,
//! `binary/wire.rs` or `binary/check.rs`.

pub(crate) use slopvac_plugin::from_value;

#[cfg(test)]
mod tests {
    /// Each `#[serde(untagged)]` or `#[serde(flatten)]` in the modules whose types the host
    /// decodes through [`from_value`], as `(file, attribute, the line after it)`. A new one may
    /// put a struct where the positional check does not reach, so it fails this test until it
    /// is reviewed against the module documentation and listed here.
    #[test]
    fn the_decoded_modules_add_no_untagged_enum_or_flattened_field() {
        let sources = [
            ("protocol.rs", include_str!("protocol.rs")),
            ("hooks.rs", include_str!("hooks.rs")),
            ("binary.rs", include_str!("binary.rs")),
            // The hook wire types the host decodes live in the protocol core.
            (
                "core hooks.rs",
                include_str!("../../slopvac-plugin/src/hooks.rs"),
            ),
            (
                "core protocol.rs",
                include_str!("../../slopvac-plugin/src/protocol.rs"),
            ),
            // The binary decoders moved with the extraction checks.
            (
                "core binary/wire.rs",
                include_str!("../../slopvac-plugin/src/binary/wire.rs"),
            ),
            (
                "core binary/check.rs",
                include_str!("../../slopvac-plugin/src/binary/check.rs"),
            ),
        ];
        let mut found = Vec::new();
        for (file, text) in sources {
            let lines: Vec<&str> = text.lines().map(str::trim).collect();
            for (i, line) in lines.iter().enumerate() {
                for attr in ["untagged", "flatten"] {
                    if line.starts_with("#[serde(") && line.contains(attr) {
                        let next = lines.get(i + 1).copied().unwrap_or_default();
                        found.push((file, attr, next));
                    }
                }
            }
        }

        assert_eq!(
            found,
            [
                ("core hooks.rs", "flatten", "pub document: Document,"),
                ("core protocol.rs", "untagged", "pub enum Claims {"),
            ]
        );
    }
}
