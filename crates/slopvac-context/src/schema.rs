//! Pieces shared by the plugin file structs (`schemas/v3/genre.schema.json` and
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

/// The tags under which the genre and tagger readers take a string: none, `!` and `!!str`.
const STRING_TAGS: &[&str] = &["!", "!!str", "tag:yaml.org,2002:str"];

/// The tags under which a budget takes a number, besides [`STRING_TAGS`].
pub(crate) const NUMBER_TAGS: &[&str] = &[
    "!!int",
    "tag:yaml.org,2002:int",
    "!!float",
    "tag:yaml.org,2002:float",
];

/// The tags under which a table of category settings takes a mapping.
pub(crate) const MAPPING_TAGS: &[&str] = &["!!map", "tag:yaml.org,2002:map"];

/// Read a `T` and refuse it when the YAML node carries a tag outside `STRING_TAGS` and `extra`.
/// The tag check sits at the YAML boundary: `serde_saphyr::Tagged` reports the node's tag, and
/// any other deserializer reports none, so a JSON or TOML value reads unchanged.
pub(crate) fn untagged<'de, D, T>(
    d: D,
    extra: &[&str],
    expected: &dyn de::Expected,
) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    untagged_by(d, |_| extra, expected)
}

/// [`untagged`], with the further tags chosen by the value the node read as.
pub(crate) fn untagged_by<'de, 'a, D, T>(
    d: D,
    extra: impl FnOnce(&T) -> &'a [&'a str],
    expected: &dyn de::Expected,
) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    let serde_saphyr::Tagged(value, tag) = serde_saphyr::Tagged::<T>::deserialize(d)?;
    let extra = extra(&value);
    match tag {
        Some(tag) if !STRING_TAGS.contains(&tag.as_str()) && !extra.contains(&tag.as_str()) => Err(
            de::Error::invalid_type(de::Unexpected::Other(&tag), expected),
        ),
        _ => Ok(value),
    }
}

/// A scalar read as a string, however the deserializer delivers it. `deserialize_str` lets the
/// YAML reader check the node: it refuses a null, a mapping, a sequence and a scalar under a
/// non-string tag, and it reads `false` or `off` as the text written, not as a boolean.
struct Name(String);

impl<'de> Deserialize<'de> for Name {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Name;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&ContextMessage::StringExpected.to_string())
            }

            fn visit_str<E: de::Error>(self, name: &str) -> Result<Name, E> {
                Ok(Name(name.to_owned()))
            }

            fn visit_string<E: de::Error>(self, name: String) -> Result<Name, E> {
                Ok(Name(name))
            }
        }
        d.deserialize_str(V)
    }
}

/// The names of a unit enum, for the refusal of a value that is none of them.
struct OneOf(&'static [&'static str]);

impl de::Expected for OneOf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            &ContextMessage::OneOfNames {
                names: format!("{:?}", self.0),
            }
            .to_string(),
        )
    }
}

/// Read the name of a unit variant from a plain, quoted or `!!str` string, owned or borrowed.
/// The YAML reader refuses every other node at the field, with its position: a null, a boolean
/// tag, a number, a mapping such as the one-entry map form `{<name>: null}` that a derived enum
/// also takes, a sequence, and a scalar under any other tag, such as `!!binary`. A plain `false`
/// or `no` is the text `false` or `no`, which names no variant. `find` maps a name to its
/// variant, so the spellings stay with the type that owns them.
pub(crate) fn unit_variant<'de, D, T>(
    d: D,
    names: &'static [&'static str],
    find: fn(&str) -> Option<T>,
) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Name(name) = untagged(d, &[], &OneOf(names))?;
    find(&name).ok_or_else(|| de::Error::unknown_variant(&name, names))
}

/// Implement `Deserialize` for a unit enum through [`unit_variant`]: `Type, [Variant =>
/// "spelling", ...]`.
macro_rules! plain_name_enum {
    ($ty:ident, [$($variant:ident => $name:literal),+ $(,)?]) => {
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
