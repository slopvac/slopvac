//! Schema-only helpers for the doctor report.
//!
//! The report's closed string sets are `&'static str` fields, and its paths and messages are
//! plain strings, so the derive cannot say what the published `doctor-report.schema.json` says
//! about them. Each helper here writes that shape and changes nothing about the JSON the report
//! serializes.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};

/// A path made safe to print. Shared as `$defs/Path`.
pub(super) struct PathText;

impl JsonSchema for PathText {
    fn schema_name() -> Cow<'static, str> {
        "Path".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A path made safe to print: relative to the working directory (`.` for the directory itself), or `<external>/<file name>` outside it.",
            "type": "string",
            "minLength": 1
        })
    }
}

/// A human message with no absolute path. Shared as `$defs/Message`.
pub(super) struct MessageText;

impl JsonSchema for MessageText {
    fn schema_name() -> Cow<'static, str> {
        "Message".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A human message with no absolute path. Not an interface: branch on the status fields.",
            "type": "string",
            "minLength": 1
        })
    }
}

/// A message, or `null` when there is nothing to say.
pub(super) fn nullable_message(generator: &mut SchemaGenerator) -> Schema {
    let message = generator.subschema_for::<MessageText>();
    json_schema!({ "oneOf": [message, { "type": "null" }] })
}

/// `schema_version`: the shared definition, so the report and every other artifact agree.
pub(super) fn schema_version(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "$ref": "common.schema.json#/$defs/SchemaVersion" })
}

/// How the binary was installed. The set grows, so a consumer must tolerate a new value.
pub(super) fn install_method(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "enum": ["installer", "uv-tool", "uvx", "pip", "uv-pip", "homebrew", "mise", "cargo", "unknown"],
        "x-slopvac-extensible": true
    })
}

/// Whether update checks run.
pub(super) fn update_checks(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "enum": ["enabled", "disabled"] })
}

/// Why update checks are off, or `null` when they run.
pub(super) fn update_disabled_by(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "enum": [null, "offline", "ci", "env", "config"],
        "x-slopvac-extensible": true
    })
}

/// What the cached update check says about the running version.
pub(super) fn update_state(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "enum": ["available", "current", "unknown"] })
}

/// The sources that turned offline mode on, each listed once.
pub(super) fn offline_sources(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "array",
        "uniqueItems": true,
        "items": { "enum": ["flag", "env", "config"], "x-slopvac-extensible": true }
    })
}

/// The layer a config file came from. The set grows, so a consumer must tolerate a new value.
pub(super) fn config_layer(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "enum": ["explicit", "project", "extends"],
        "x-slopvac-extensible": true
    })
}

/// What reading the lockfile showed.
pub(super) fn lockfile_status(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "enum": ["absent", "ok", "invalid", "unreadable"] })
}

/// What a locked plugin is.
pub(super) fn plugin_kind(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "enum": ["data", "code"] })
}

/// How a locked plugin stands against the store. The set grows.
pub(super) fn plugin_state(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "enum": ["recorded", "in-place", "changed", "tampered", "not-installed"],
        "x-slopvac-extensible": true
    })
}

/// The status of a route before any spawn (doctor.md, section 2.4). The set grows.
pub(super) fn route_status(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "enum": [
            "ready",
            "untrusted",
            "revoked",
            "hash-mismatch",
            "not-installed",
            "unclaimed",
            "offline-refused",
            "unsupported",
            "refused"
        ],
        "x-slopvac-extensible": true
    })
}

/// Mark a closed set as open to new values, so a consumer tolerates a value it does not know.
pub(super) fn extensible(schema: &mut Schema) {
    schema.insert("x-slopvac-extensible".into(), true.into());
}

/// How the load of a locked plugin ended. The set grows.
pub(super) fn plugin_load_status(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "enum": ["loaded", "refused"],
        "x-slopvac-extensible": true
    })
}

/// A stable kebab-case code.
pub(super) fn code(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "string",
        "pattern": "^[a-z][a-z0-9]*(-[a-z0-9]+)*(?![\\s\\S])"
    })
}

/// What the revocation list cache holds. The set grows.
pub(super) fn revocations_status(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "enum": ["ok", "expired", "absent", "invalid"],
        "x-slopvac-extensible": true
    })
}

/// A UTC time as `YYYY-MM-DDTHH:MM:SSZ`, or `null`.
pub(super) fn nullable_utc_time(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "oneOf": [
            {
                "type": "string",
                "format": "date-time",
                "pattern": "^[0-9]{4}-(?:(?:0[13578]|1[02])-(?:0[1-9]|[12][0-9]|3[01])|(?:0[469]|11)-(?:0[1-9]|[12][0-9]|30)|02-(?:0[1-9]|1[0-9]|2[0-9]))T(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9]Z(?![\\s\\S])"
            },
            { "type": "null" }
        ]
    })
}

/// A model name that doctor prints, or `null`.
pub(super) fn nullable_model(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "oneOf": [
            {
                "type": "string",
                "pattern": "^[A-Za-z0-9][A-Za-z0-9._:/@+#-]{0,127}(?![\\s\\S])"
            },
            { "type": "null" }
        ]
    })
}

/// A stable kebab-case code, or `null` when there is no refusal.
pub(super) fn nullable_code(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "oneOf": [
            {
                "type": "string",
                "pattern": "^[a-z][a-z0-9]*(-[a-z0-9]+)*(?![\\s\\S])"
            },
            { "type": "null" }
        ]
    })
}

/// The canonical registry host of a pin, as `PinScope` writes it: ASCII lowercase labels of at
/// most 253 bytes, no port or a port from 1 to 65535 without leading zeros and other than the
/// default 443. The field is omitted for an older report, never `null`.
pub(super) fn pin_registry(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": "string",
        "pattern": concat!(
            r"^(?=[^:]{1,253}(?::|(?![\s\S])))[a-z0-9-]+(\.[a-z0-9-]+)*",
            r"(:(?!443(?![\s\S]))([1-9][0-9]{0,3}|[1-5][0-9]{4}|6[0-4][0-9]{3}|65[0-4][0-9]{2}|655[0-2][0-9]|6553[0-5]))?",
            r"(?![\s\S])"
        )
    })
}

/// What reading the trust store showed.
pub(super) fn trust_status(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "enum": ["absent", "ok", "unreadable"] })
}
