//! Pieces shared by the pack file structs (`schemas/v3/genre.schema.json` and
//! `tagger.schema.json`): the `x-` extension rule and the bounds. The name checks are
//! `slopvac_model::is_slug` and `slopvac_config::{is_ref, is_rule_key}`.

use std::fmt;

use serde::Deserialize;
use serde::de::{self, IgnoredAny, MapAccess, Visitor};

use slopvac_config::tree::{Node, Value};
use slopvac_config::{BUDGET_NONE, RULE_LEVELS};

use slopvac_model::SchemaVersion;

use crate::Error;
use crate::declarative::Unit;
use crate::genre::{Profile, SIGNAL_KIND_NAMES};
use crate::structural::Scope;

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

/// Whether `key` is a name of a unit enum of a genre or tagger, or the number of a variant.
fn is_unit_name(key: &str) -> bool {
    [
        RULE_LEVELS,
        &[BUDGET_NONE],
        &SIGNAL_KIND_NAMES,
        Profile::NAMES,
        Unit::NAMES,
        Scope::NAMES,
    ]
    .iter()
    .any(|names| names.contains(&key))
        || (!key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()))
}

/// The first one-entry mapping in `node`, outside `x-` extensions, whose key is a unit name
/// and whose value is null. A derived enum took a name in that form, `{error: ~}`. The key is
/// no field of a genre or tagger, and a null is no value of one, so the reader refuses the
/// mapping before the typed read, with the position of the map.
fn map_form(node: &Node) -> Option<(&Node, &str)> {
    match &node.value {
        Value::Table(entries) => match entries.as_slice() {
            [only] if only.node.value == Value::Null && is_unit_name(&only.key) => {
                Some((node, &only.key))
            }
            _ => entries
                .iter()
                .filter(|e| !e.key.starts_with("x-"))
                .find_map(|e| map_form(&e.node)),
        },
        Value::Array(items) => items.iter().find_map(map_form),
        _ => None,
    }
}

/// Read a YAML text as `T`. A name of a unit enum in the one-entry map form is refused as
/// [`Error::UnitMap`].
pub(crate) fn read_yaml<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Error> {
    if let Ok(tree) = slopvac_config::tree::parse_yaml(text)
        && let Some((node, key)) = map_form(&tree)
    {
        let (line, column) = slopvac_config::tree::LineIndex::new(text).line_col(node.span.start);
        return Err(Error::UnitMap {
            name: key.to_owned(),
            line: line as u64,
            column: column as u64,
        });
    }
    serde_saphyr::from_str(text).map_err(Error::Yaml)
}

/// Read a unit enum from its plain name, through `unit_variant`.
macro_rules! plain_name_enum {
    ($ty:ident { $($name:literal => $variant:ident),+ $(,)? }) => {
        impl<'de> serde::Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                $crate::schema::unit_variant(d, Self::NAMES, |name| match name {
                    $($name => Some(Self::$variant),)+
                    _ => None,
                })
            }
        }

        impl $ty {
            /// The plain names of the variants.
            pub(crate) const NAMES: &'static [&'static str] = &[$($name),+];
        }
    };
}
pub(crate) use plain_name_enum;

/// Read the name of a unit variant the way a derived enum does, through `deserialize_enum`, so
/// the parser refuses a `!!binary` tag, a null and a sequence with its own message and a bare
/// `off` stays a string. `read_yaml` has already refused the one-entry map form, so a name comes
/// as a plain string. `find` maps a name to its variant, so the spellings stay with the type
/// that owns them.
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

        fn visit_enum<A: de::EnumAccess<'de>>(self, data: A) -> Result<T, A::Error> {
            let (name, variant) = data.variant::<String>()?;
            de::VariantAccess::unit_variant(variant)?;
            (self.find)(&name).ok_or_else(|| de::Error::unknown_variant(&name, self.names))
        }
    }

    d.deserialize_enum("", names, V { names, find })
}
