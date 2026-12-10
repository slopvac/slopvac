//! Pieces shared by the pack file structs (`schemas/v3/genre.schema.json` and
//! `tagger.schema.json`): the `x-` extension rule and the bounds. The name checks are
//! `slopvac_model::is_slug` and `slopvac_config::{is_ref, is_rule_key}`.

use std::cell::Cell;
use std::fmt;

use serde::Deserialize;
use serde::de::{self, IgnoredAny, MapAccess, Visitor};

use slopvac_config::BUDGET_NONE;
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
                f.write_str("only known keys and keys that start with `x-`")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Extensions, A::Error> {
                while let Some(key) = map.next_key::<String>()? {
                    if !key.starts_with("x-") {
                        return Err(de::Error::custom(format!("unknown field `{key}`")));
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
        Err(Error::Parse(format!(
            "{what}: schema_version is {v}, expected {expected}"
        )))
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

thread_local! {
    /// The name that the last map refusal of `unit_variant` showed. `read_yaml` takes it, so the
    /// refusal comes out of the reader as its own error, not as the parser's message.
    static UNIT_MAP: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Refuse the one-entry map form `{<name>: null}` of a unit enum. The refusal shows the key
/// only when it is a name of the type, so no file text reaches the message.
fn refuse_map<'de, A: de::MapAccess<'de>>(mut map: A, names: &'static [&'static str]) -> A::Error {
    let key = map.next_key::<String>().ok().flatten();
    let name = names
        .iter()
        .copied()
        .find(|n| Some(*n) == key.as_deref())
        .or_else(|| names.first().copied())
        .unwrap_or_default();
    UNIT_MAP.set(Some(name));
    de::Error::custom(
        ContextMessage::UnitMapForm {
            name: name.to_owned(),
        }
        .to_string(),
    )
}

/// The name that the last map refusal showed, once.
fn take_unit_map() -> Option<&'static str> {
    UNIT_MAP.take()
}

/// Read a YAML text as `T`. A binary scalar stays text and `off` stays a string, so a unit enum
/// takes plain names only. A refused map form comes out as [`Error::UnitMap`].
pub(crate) fn read_yaml<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Error> {
    let mut options = serde_saphyr::Options::default();
    options.strict_booleans = true;
    options.ignore_binary_tag_for_string = true;
    take_unit_map();
    serde_saphyr::from_str_with_options(text, options).map_err(|source| match take_unit_map() {
        Some(name) => Error::UnitMap {
            name,
            source: Box::new(source),
        },
        None => Error::Yaml(source),
    })
}

/// Read a unit enum from its plain name, through `unit_variant`.
macro_rules! plain_name_enum {
    ($ty:ident { $($name:literal => $variant:ident),+ $(,)? }) => {
        impl<'de> serde::Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                $crate::schema::unit_variant(d, &[$($name),+], |name| match name {
                    $($name => Some(Self::$variant),)+
                    _ => None,
                })
            }
        }
    };
}
pub(crate) use plain_name_enum;

/// Read the name of a unit variant as a plain string, the only form that `config.toml`,
/// `genre.schema.json` and the config `Level` take. The one-entry map `{<name>: null}` of a
/// derived enum is refused with a message that names the plain form, and any other value that
/// is no string keeps the parser's own refusal. `find` maps a name to its variant, so the
/// spellings stay with the type that owns them.
pub(crate) fn unit_variant<'de, D, T>(
    d: D,
    names: &'static [&'static str],
    find: fn(&str) -> Option<T>,
) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct V<T> {
        names: &'static [&'static str],
        find: fn(&str) -> Option<T>,
    }

    impl<'de, T> Visitor<'de> for V<T> {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "one of {:?}", self.names)
        }

        fn visit_str<E: de::Error>(self, name: &str) -> Result<T, E> {
            (self.find)(name).ok_or_else(|| E::unknown_variant(name, self.names))
        }

        fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            Err(refuse_map(map, self.names))
        }
    }

    d.deserialize_any(V { names, find })
}

impl<'de> Deserialize<'de> for crate::Budget {
    /// A number, or the string `none`. The one-entry map form of `none` is refused.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;

        impl<'de> Visitor<'de> for V {
            type Value = crate::Budget;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "a number or `none`")
            }

            fn visit_f64<E: de::Error>(self, n: f64) -> Result<Self::Value, E> {
                Ok(crate::Budget::Limit(n))
            }

            #[expect(clippy::cast_precision_loss, reason = "a budget is a small number")]
            fn visit_i64<E: de::Error>(self, n: i64) -> Result<Self::Value, E> {
                self.visit_f64(n as f64)
            }

            #[expect(clippy::cast_precision_loss, reason = "a budget is a small number")]
            fn visit_u64<E: de::Error>(self, n: u64) -> Result<Self::Value, E> {
                self.visit_f64(n as f64)
            }

            fn visit_str<E: de::Error>(self, name: &str) -> Result<Self::Value, E> {
                (name == BUDGET_NONE)
                    .then_some(crate::Budget::None(crate::NoBudget::None))
                    .ok_or_else(|| E::unknown_variant(name, &[BUDGET_NONE]))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                Err(refuse_map(map, &[BUDGET_NONE]))
            }
        }

        d.deserialize_any(V)
    }
}
