//! Typed decode of a parsed message: a struct must be a JSON object, not a positional array.
//!
//! serde derive also reads a struct from a sequence, its fields in order, so `[1, 2]` decodes
//! as a `Span`. The protocol gives every message shape `type: object` and says that a field of
//! the wrong type makes the message invalid (plugin-protocol.md section 9), so the host decodes
//! through [`from_value`], which refuses that positional form. The adapter is crate-private and
//! covers only the host's protocol types. It hands a map key to serde as a borrowed string, so a
//! map whose key type is not a string type (`BTreeMap<u8, _>`) fails here, though
//! `serde_json::from_value` would decode it. No protocol type has such a map.
//!
//! The check covers each struct that serde asks this deserializer for: the top value, a field,
//! a list element, an `Option` and an externally tagged enum variant. It does not cover a struct
//! inside an `#[serde(untagged)]` enum or behind `#[serde(flatten)]`: serde buffers that value
//! and decodes it with its own deserializer, which reads the positional form. No type the host
//! decodes through here holds a struct on either path. The one untagged enum, `Formats` in
//! `HookDecl` (`protocol.rs`), holds a list of strings or an ignored value, and the one flattened
//! field, `FindingsDocument::document` (`hooks.rs`), is on a type the host only serializes. The
//! test `the_decoded_modules_add_no_untagged_enum_or_flattened_field` fails when another one
//! appears in `protocol.rs`, `hooks.rs` or `binary.rs`.

use serde::de::{
    self, DeserializeOwned, DeserializeSeed, EnumAccess, MapAccess, SeqAccess, Unexpected,
    VariantAccess, Visitor,
};
use serde_json::{Error, Value};

/// Decode `v` as `T`, refusing a struct given in any form other than a JSON object wherever
/// serde asks this deserializer for it. A struct inside an untagged enum or a flattened field
/// is not checked; the module documentation lists the wire shapes this covers.
///
/// # Errors
/// The decode error, when `v` does not have the shape of `T`.
pub(crate) fn from_value<T: DeserializeOwned>(v: &Value) -> Result<T, Error> {
    T::deserialize(ObjectOnly(v))
}

/// A deserializer over a borrowed value whose structs must be objects.
struct ObjectOnly<'a>(&'a Value);

fn unexpected(v: &Value) -> Unexpected<'_> {
    match v {
        Value::Null => Unexpected::Unit,
        Value::Bool(b) => Unexpected::Bool(*b),
        Value::Number(n) => n.as_u64().map_or_else(
            || {
                n.as_i64().map_or_else(
                    || Unexpected::Float(n.as_f64().unwrap_or(f64::NAN)),
                    Unexpected::Signed,
                )
            },
            Unexpected::Unsigned,
        ),
        Value::String(s) => Unexpected::Str(s),
        Value::Array(_) => Unexpected::Seq,
        Value::Object(_) => Unexpected::Map,
    }
}

/// Forward a scalar request to the value's own deserializer: no nested value can hold a struct.
macro_rules! scalar {
    ($($method:ident),* $(,)?) => {
        $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            de::Deserializer::$method(self.0, visitor)
        })*
    };
}

impl<'de> de::Deserializer<'de> for ObjectOnly<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Array(items) => visitor.visit_seq(Items(items.iter())),
            Value::Object(map) => visitor.visit_map(Entries {
                entries: map.iter(),
                value: None,
            }),
            other => de::Deserializer::deserialize_any(other, visitor),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            Value::Object(_) => self.deserialize_any(visitor),
            other => Err(de::Error::invalid_type(unexpected(other), &visitor)),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            Value::Object(map) if map.len() == 1 => match map.iter().next() {
                Some((variant, value)) => visitor.visit_enum(Variant { variant, value }),
                None => de::Deserializer::deserialize_enum(self.0, name, variants, visitor),
            },
            other => de::Deserializer::deserialize_enum(other, name, variants, visitor),
        }
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_any(visitor)
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_any(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_any(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_any(visitor)
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_unit_struct(self.0, name, visitor)
    }

    scalar! {
        deserialize_bool, deserialize_i8, deserialize_i16, deserialize_i32, deserialize_i64,
        deserialize_i128, deserialize_u8, deserialize_u16, deserialize_u32, deserialize_u64,
        deserialize_u128, deserialize_f32, deserialize_f64, deserialize_char, deserialize_str,
        deserialize_string, deserialize_bytes, deserialize_byte_buf, deserialize_unit,
        deserialize_identifier, deserialize_ignored_any,
    }
}

/// The elements of an array, each under the same rule.
struct Items<'a>(std::slice::Iter<'a, Value>);

impl<'de> SeqAccess<'de> for Items<'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        self.0
            .next()
            .map(|v| seed.deserialize(ObjectOnly(v)))
            .transpose()
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }
}

/// The entries of an object, each value under the same rule.
struct Entries<'a> {
    entries: serde_json::map::Iter<'a>,
    value: Option<&'a Value>,
}

impl<'de> MapAccess<'de> for Entries<'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        let Some((key, value)) = self.entries.next() else {
            return Ok(None);
        };
        self.value = Some(value);
        seed.deserialize(de::value::BorrowedStrDeserializer::new(key))
            .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        // serde asks for a value only after its key, so the fallback is never read.
        seed.deserialize(ObjectOnly(self.value.take().unwrap_or(&Value::Null)))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.entries.len())
    }
}

/// An enum given as an object of one entry: the variant name and its content.
struct Variant<'a> {
    variant: &'a str,
    value: &'a Value,
}

impl<'de> EnumAccess<'de> for Variant<'de> {
    type Error = Error;
    type Variant = ObjectOnly<'de>;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), Error> {
        let name = de::value::BorrowedStrDeserializer::<'de, Error>::new(self.variant);
        seed.deserialize(name).map(|v| (v, ObjectOnly(self.value)))
    }
}

impl<'de> VariantAccess<'de> for ObjectOnly<'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        de::Deserialize::deserialize(self)
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        seed.deserialize(self)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_any(self, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_struct(self, "", fields, visitor)
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::{Map, json};

    use super::*;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Inner {
        a: u64,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        inner: Inner,
        list: Vec<Inner>,
        maybe: Option<Inner>,
        #[serde(default)]
        kind: Option<Kind>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "kebab-case")]
    enum Kind {
        Plain,
        Holds(Inner),
    }

    #[test]
    fn an_object_at_every_depth_decodes_as_serde_json_decodes_it() {
        let v = json!({"inner": {"a": 1}, "list": [{"a": 2}], "maybe": null, "kind": "plain", "x": [1]});
        let ours: Outer = from_value(&v).unwrap();

        assert_eq!(ours, serde_json::from_value::<Outer>(v).unwrap());
    }

    #[rstest::rstest]
    #[case::top(json!([{"a": 1}, [], null]))]
    #[case::field(json!({"inner": [1], "list": [], "maybe": null}))]
    #[case::element(json!({"inner": {"a": 1}, "list": [[2]], "maybe": null}))]
    #[case::option(json!({"inner": {"a": 1}, "list": [], "maybe": [3]}))]
    #[case::variant(json!({"inner": {"a": 1}, "list": [], "maybe": null, "kind": {"holds": [4]}}))]
    fn a_struct_given_as_an_array_is_refused_at_any_depth(#[case] v: Value) {
        assert!(
            serde_json::from_value::<Outer>(v.clone()).is_ok(),
            "serde_json reads it"
        );

        let err = from_value::<Outer>(&v).unwrap_err();

        assert!(err.is_data(), "{err}");
    }

    #[test]
    fn a_map_keeps_its_keys() {
        let v = json!({"k": {"a": 1}});

        let got: Map<String, Value> = from_value(&v).unwrap();

        assert_eq!(got, v.as_object().cloned().unwrap());
    }

    /// The limit the module documentation states: serde decodes an untagged enum's buffered
    /// value with its own deserializer, so the positional form gets through there.
    #[test]
    fn an_untagged_enum_still_reads_a_struct_from_an_array() {
        #[derive(Debug, Deserialize)]
        #[serde(untagged)]
        enum Either {
            Struct(Inner),
        }

        let got = from_value::<Either>(&json!([5]));

        assert!(matches!(got, Ok(Either::Struct(Inner { a: 5 }))), "{got:?}");
    }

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
                ("protocol.rs", "untagged", "enum Formats {"),
                ("hooks.rs", "flatten", "pub document: Document,"),
            ]
        );
    }
}
