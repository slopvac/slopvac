//! Typed decode of a parsed message: a struct must be a JSON object, not a positional array.
//!
//! serde derive also reads a struct from a sequence, its fields in order, so `[1, 2]` decodes
//! as a `Span`. The protocol gives every message shape `type: object` and says that a field of
//! the wrong type makes the message invalid (plugin-protocol.md section 9), so both sides decode
//! through [`from_value`], which refuses that positional form. It hands a map key to serde as a
//! borrowed string, so a map whose key type is not a string type (`BTreeMap<u8, _>`) fails
//! here, though `serde_json::from_value` would decode it. No protocol type has such a map.
//!
//! The check covers each struct that serde asks this deserializer for: the top value, a field,
//! a list element, an `Option` and an externally tagged enum variant. It does not cover a struct
//! inside an `#[serde(untagged)]` enum or behind `#[serde(flatten)]`: serde buffers that value
//! and decodes it with its own deserializer, which reads the positional form. A caller keeps
//! such shapes out of the types it decodes here.

use std::cell::RefCell;
use std::fmt;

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
pub fn from_value<T: DeserializeOwned>(v: &Value) -> Result<T, Error> {
    from_value_at(v).map_err(|e| e.error)
}

/// [`from_value`], with the place of the refusal: the JSON Pointer (RFC 6901) of the value
/// whose decode failed, relative to `v`. A value of the wrong type is its own place. A
/// missing field, an unknown field or a check of the whole value is the place of the object
/// that holds it, as a JSON Schema validator reports the instance location of `required`.
///
/// # Errors
/// The decode error and its place, when `v` does not have the shape of `T`.
pub fn from_value_at<T: DeserializeOwned>(v: &Value) -> Result<T, DecodeError> {
    let failed = RefCell::new(None);
    let result = T::deserialize(ObjectOnly {
        value: v,
        at: Path::Root,
        failed: &failed,
    });
    result.map_err(|error| DecodeError {
        pointer: failed.into_inner().unwrap_or_default(),
        error,
    })
}

/// A typed decode that failed, and where.
#[derive(Debug)]
#[non_exhaustive]
pub struct DecodeError {
    /// The JSON Pointer of the value whose decode failed, relative to the decoded value; empty
    /// for the value itself.
    pub pointer: String,
    /// The decode error.
    pub error: Error,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.error, f)
    }
}

impl std::error::Error for DecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Where a value sits below the decoded one. It is rendered as a pointer only when a decode
/// fails, so a successful decode builds no string.
#[derive(Clone, Copy)]
enum Path<'a> {
    Root,
    Key(&'a Path<'a>, &'a str),
    Index(&'a Path<'a>, usize),
}

impl Path<'_> {
    fn pointer(&self) -> String {
        match self {
            Self::Root => String::new(),
            Self::Key(parent, key) => {
                format!(
                    "{}/{}",
                    parent.pointer(),
                    key.replace('~', "~0").replace('/', "~1")
                )
            }
            Self::Index(parent, i) => format!("{}/{i}", parent.pointer()),
        }
    }
}

/// A deserializer over a borrowed value whose structs must be objects. `at` is the place of
/// `value`. The deepest value whose decode fails writes its place to `failed`: it fails first,
/// and each value that holds it then finds the place taken. The holder of a child notes the
/// child too, so a type's own check after its fields decoded, which fails outside every
/// method of this deserializer, still names that type's value.
#[derive(Clone, Copy)]
struct ObjectOnly<'a, 'p> {
    value: &'a Value,
    at: Path<'p>,
    failed: &'p RefCell<Option<String>>,
}

impl ObjectOnly<'_, '_> {
    /// Note this value's place as the failed one unless a deeper value failed first.
    fn note<T>(self, result: Result<T, Error>) -> Result<T, Error> {
        if result.is_err() {
            let mut failed = self.failed.borrow_mut();
            if failed.is_none() {
                *failed = Some(self.at.pointer());
            }
        }
        result
    }
}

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
            self.note(de::Deserializer::$method(self.value, visitor))
        })*
    };
}

impl<'de> de::Deserializer<'de> for ObjectOnly<'de, '_> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let result = match self.value {
            Value::Array(items) => visitor.visit_seq(Items {
                items: items.iter().enumerate(),
                parent: self,
            }),
            Value::Object(map) => visitor.visit_map(Entries {
                rest: map.iter(),
                value: None,
                parent: self,
            }),
            other => de::Deserializer::deserialize_any(other, visitor),
        };
        self.note(result)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.value {
            Value::Object(_) => self.deserialize_any(visitor),
            other => self.note(Err(de::Error::invalid_type(unexpected(other), &visitor))),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.value {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        let result = visitor.visit_newtype_struct(self);
        self.note(result)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        let result = match self.value {
            Value::Object(map) if map.len() == 1 => match map.iter().next() {
                Some((name, value)) => visitor.visit_enum(Variant {
                    name,
                    value,
                    parent: self,
                }),
                None => de::Deserializer::deserialize_enum(self.value, name, variants, visitor),
            },
            other => de::Deserializer::deserialize_enum(other, name, variants, visitor),
        };
        self.note(result)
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
        self.note(de::Deserializer::deserialize_unit_struct(
            self.value, name, visitor,
        ))
    }

    scalar! {
        deserialize_bool, deserialize_i8, deserialize_i16, deserialize_i32, deserialize_i64,
        deserialize_i128, deserialize_u8, deserialize_u16, deserialize_u32, deserialize_u64,
        deserialize_u128, deserialize_f32, deserialize_f64, deserialize_char, deserialize_str,
        deserialize_string, deserialize_bytes, deserialize_byte_buf, deserialize_unit,
        deserialize_identifier, deserialize_ignored_any,
    }
}

/// The elements of an array, each under the same rule and at its index below `parent`.
struct Items<'a, 'p> {
    items: std::iter::Enumerate<std::slice::Iter<'a, Value>>,
    parent: ObjectOnly<'a, 'p>,
}

impl<'de> SeqAccess<'de> for Items<'de, '_> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        let Some((i, value)) = self.items.next() else {
            return Ok(None);
        };
        let child = ObjectOnly {
            value,
            at: Path::Index(&self.parent.at, i),
            failed: self.parent.failed,
        };
        child.note(seed.deserialize(child)).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.items.len())
    }
}

/// The entries of an object, each value under the same rule and at its key below `parent`.
struct Entries<'a, 'p> {
    rest: serde_json::map::Iter<'a>,
    value: Option<(&'a str, &'a Value)>,
    parent: ObjectOnly<'a, 'p>,
}

impl<'de> MapAccess<'de> for Entries<'de, '_> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        let Some((key, value)) = self.rest.next() else {
            return Ok(None);
        };
        self.value = Some((key, value));
        seed.deserialize(de::value::BorrowedStrDeserializer::new(key))
            .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        // serde asks for a value only after its key, so the fallback is never read.
        let (key, value) = self.value.take().unwrap_or(("", &Value::Null));
        let child = ObjectOnly {
            value,
            at: Path::Key(&self.parent.at, key),
            failed: self.parent.failed,
        };
        child.note(seed.deserialize(child))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.rest.len())
    }
}

/// An enum given as an object of one entry: the variant name and its content.
struct Variant<'a, 'p> {
    name: &'a str,
    value: &'a Value,
    parent: ObjectOnly<'a, 'p>,
}

/// The content of a variant, at the variant name below the enum's place.
struct Content<'a, 'p> {
    variant: &'a str,
    value: &'a Value,
    parent: ObjectOnly<'a, 'p>,
}

impl<'de, 'p> EnumAccess<'de> for Variant<'de, 'p> {
    type Error = Error;
    type Variant = Content<'de, 'p>;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), Error> {
        let name = de::value::BorrowedStrDeserializer::<'de, Error>::new(self.name);
        seed.deserialize(name).map(|v| {
            (
                v,
                Content {
                    variant: self.name,
                    value: self.value,
                    parent: self.parent,
                },
            )
        })
    }
}

impl<'de> Content<'de, '_> {
    fn content(&self) -> ObjectOnly<'de, '_> {
        ObjectOnly {
            value: self.value,
            at: Path::Key(&self.parent.at, self.variant),
            failed: self.parent.failed,
        }
    }
}

impl<'de> VariantAccess<'de> for Content<'de, '_> {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        let content = self.content();
        content.note(de::Deserialize::deserialize(content))
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        let content = self.content();
        content.note(seed.deserialize(content))
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_any(self.content(), visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        de::Deserializer::deserialize_struct(self.content(), "", fields, visitor)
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

    /// The place of a refusal: the value of the wrong type itself, or the object that lacks a
    /// field, with `~` and `/` escaped in a key (RFC 6901).
    #[rstest::rstest]
    #[case::root(json!([]), "")]
    #[case::wrong_type(json!({"inner": {"a": "x"}, "list": [], "maybe": null}), "/inner/a")]
    #[case::element(json!({"inner": {"a": 1}, "list": [{"a": 1}, {"a": -1}], "maybe": null}), "/list/1/a")]
    #[case::missing_field(json!({"inner": {}, "list": [], "maybe": null}), "/inner")]
    #[case::missing_top_field(json!({"list": [], "maybe": null}), "")]
    #[case::option(json!({"inner": {"a": 1}, "list": [], "maybe": {"a": true}}), "/maybe/a")]
    #[case::unknown_variant(json!({"inner": {"a": 1}, "list": [], "maybe": null, "kind": "chmod"}), "/kind")]
    #[case::variant_content(json!({"inner": {"a": 1}, "list": [], "maybe": null, "kind": {"holds": {"a": 1.5}}}), "/kind/holds/a")]
    fn a_refusal_names_its_place(#[case] v: Value, #[case] pointer: &str) {
        let err = from_value_at::<Outer>(&v).unwrap_err();

        assert_eq!(err.pointer, pointer, "{}", err.error);
    }

    /// A type that checks itself after its fields decoded fails at its own place.
    #[test]
    fn a_check_after_the_fields_names_the_checked_value() {
        #[derive(Debug)]
        struct Even;
        impl<'de> serde::Deserialize<'de> for Even {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let n = u64::deserialize(d)?;
                if n % 2 == 0 {
                    Ok(Self)
                } else {
                    Err(de::Error::custom("odd"))
                }
            }
        }
        #[derive(Debug, Deserialize)]
        #[expect(dead_code, reason = "decoded for its check only")]
        struct Holder {
            list: Vec<Even>,
        }

        let err = from_value_at::<Holder>(&json!({"list": [2, 3]})).unwrap_err();

        assert_eq!(err.pointer, "/list/1");
    }

    #[test]
    fn a_key_is_escaped_in_the_place() {
        let v = json!({"a/b~c": {"a": "x"}});

        let err = from_value_at::<std::collections::BTreeMap<String, Inner>>(&v).unwrap_err();

        assert_eq!(err.pointer, "/a~1b~0c/a");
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
}
