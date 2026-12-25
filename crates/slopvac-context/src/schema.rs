//! Pieces shared by the pack file structs (`schemas/v3/genre.schema.json` and
//! `tagger.schema.json`): the `x-` extension rule and the bounds. The name checks are
//! `slopvac_model::is_slug` and `slopvac_config::{is_ref, is_rule_key}`.

use std::fmt;

use serde::Deserialize;
use serde::de::{self, IgnoredAny, MapAccess, Visitor};

use slopvac_model::SchemaVersion;

use crate::Error;
use crate::messages::ContextMessage;

/// The only `schema_version` of a genre file this crate reads: the one `slopvac-model` holds
/// in `SchemaVersion::VALUE`, which the schema states too.
pub const GENRE_SCHEMA_VERSION: u32 = SchemaVersion::VALUE as u32;

/// The only `schema_version` of a declarative tagger file this crate reads: the same
/// `SchemaVersion::VALUE`.
pub const TAGGER_SCHEMA_VERSION: u32 = SchemaVersion::VALUE as u32;

/// Keys that no field claims. Keys with the prefix `x-` are ignored; any other key is an
/// error, as in the schemas (`patternProperties` `^x-` with `additionalProperties: false`).
#[derive(Debug, Clone, Default)]
pub(crate) struct Extensions;

impl<'de> Deserialize<'de> for Extensions {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Extensions;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&ContextMessage::ExtensionsExpected.to_string())
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Extensions, A::Error> {
                while let Some(key) = map.next_key::<String>()? {
                    if !key.starts_with("x-") {
                        return Err(de::Error::custom(
                            ContextMessage::UnknownField { key }.to_string(),
                        ));
                    }
                    map.next_value::<IgnoredAny>()?;
                }
                Ok(Extensions)
            }
        }
        d.deserialize_map(V)
    }
}

/// `deserialize_with` for optional fields: absent is `None`, but a present `null` is an
/// error, because the schemas give every field a type that excludes null.
pub(crate) fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

pub(crate) fn check_schema_version(what: &str, v: u32, expected: u32) -> Result<(), Error> {
    if v == expected {
        Ok(())
    } else {
        Err(Error::Parse(
            ContextMessage::SchemaVersionMismatch {
                what: what.to_string(),
                found: u64::from(v),
                expected: u64::from(expected),
            }
            .to_string(),
        ))
    }
}

/// A signal weight and the `min_score` of a genre must be greater than this. The reader checks
/// it and the schema states it as `exclusiveMinimum`.
pub(crate) const EXCLUSIVE_MINIMUM: u32 = 0;

/// The weight of a signal that sets none.
pub(crate) const DEFAULT_WEIGHT: u32 = 1;

/// The score a genre needs to be a candidate when its `detect` sets none.
pub(crate) const DEFAULT_MIN_SCORE: u32 = 1;

/// The fewest signals of a `detect` block.
pub(crate) const MIN_SIGNALS: usize = 1;

#[cfg(test)]
mod patterns;

/// Read the name of a unit variant from a plain or quoted string. The one-entry map form
/// `{<name>: null}` that a derived enum also takes is refused with an error that names the plain
/// form, so the reader agrees with the schemas and with the config `Level`. The refusal sits at
/// the enum field and reads through `deserialize_any`, so the parser keeps its default options: a
/// plain string reaches `visit_str`, a map reaches `visit_map`, and a scalar that the
/// parser built, such as a decoded `!!binary`, reaches `visit_string` and is refused. `find` maps
/// a name to its variant, so the spellings stay with the type that owns them.
///
/// A deserializer that owns its strings, such as `serde_json::from_value`, hands every name over
/// as an owned string and is refused too; read a document through `from_str`.
pub(crate) fn unit_variant<'de, D, T>(
    d: D,
    what: &'static str,
    names: &'static [&'static str],
    find: fn(&str) -> Option<T>,
) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct V<T> {
        what: &'static str,
        names: &'static [&'static str],
        find: fn(&str) -> Option<T>,
    }

    impl<'de, T> Visitor<'de> for V<T> {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(
                &ContextMessage::OneOfNames {
                    names: format!("{:?}", self.names),
                }
                .to_string(),
            )
        }

        fn visit_str<E: de::Error>(self, name: &str) -> Result<T, E> {
            (self.find)(name).ok_or_else(|| de::Error::unknown_variant(name, self.names))
        }

        fn visit_string<E: de::Error>(self, built: String) -> Result<T, E> {
            Err(de::Error::custom(format!(
                "{}: write the name as a plain or quoted string, not a tagged one (got `{built}`)",
                self.what
            )))
        }

        /// The parser reads a plain `off` as the boolean `false` when it is asked for any
        /// value, so a bare `false` reads as the name `off`. No other spelling reads as a
        /// boolean in an enum field.
        fn visit_bool<E: de::Error>(self, v: bool) -> Result<T, E> {
            let name = if v { "true" } else { "off" };
            (self.find)(name).ok_or_else(|| de::Error::unknown_variant(name, self.names))
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<T, A::Error> {
            let key = map.next_key::<String>()?.unwrap_or_default();
            Err(de::Error::custom(format!(
                "{}: write the plain name `{key}`, not a map with that key",
                self.what
            )))
        }
    }

    d.deserialize_any(V { what, names, find })
}

/// Implement `Deserialize` for a unit enum through [`unit_variant`]: `Type, "Name", [Variant =>
/// "spelling", ...]`.
macro_rules! plain_name_enum {
    ($ty:ident, $what:literal, [$($variant:ident => $name:literal),+ $(,)?]) => {
        impl<'de> serde::Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                $crate::schema::unit_variant(d, $what, &[$($name),+], |name| match name {
                    $($name => Some(Self::$variant),)+
                    _ => None,
                })
            }
        }
    };
}
pub(crate) use plain_name_enum;
