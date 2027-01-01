//! Building blocks the schema spells out and `serde` derives do not: extension keys,
//! unique lists, validated text and absent-but-never-null members.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::hash::Hash;
use std::marker::PhantomData;
use std::ops::Deref;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::messages::RulesMessage;

/// The `x-` keys an object accepts and ignores. Any other unknown key is an error.
///
/// Embed it as `#[serde(flatten)] #[schemars(skip)]` and add `additionalProperties: false`
/// plus `patternProperties` to the struct's schema. `T` is the struct that embeds it: an
/// unknown key reports the members of `T`'s schema as the expected ones, in the words of
/// [`de::Error::unknown_field`], so the loader can name the nearest valid key.
pub(crate) struct Extensions<T>(PhantomData<fn() -> T>);

impl<T> fmt::Debug for Extensions<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Extensions")
    }
}

impl<T> Clone for Extensions<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Extensions<T> {}

impl<T> Extensions<T> {
    /// The empty marker, usable in `const fn` constructors.
    pub(crate) const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<T> Default for Extensions<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> PartialEq for Extensions<T> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<T> Eq for Extensions<T> {}

impl<T> Hash for Extensions<T> {
    fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}

/// The member names of `T`'s schema, in schema order.
fn members<T: JsonSchema>() -> Vec<String> {
    let schema = T::json_schema(&mut SchemaGenerator::default());
    schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .map_or_default(|p| p.keys().cloned().collect())
}

/// The member names of each object schema in `T`'s schema, or in a schema it refers to, that
/// requires `field`.
pub(crate) fn tables_requiring<T: JsonSchema>(field: &str) -> Vec<Vec<String>> {
    let schema = SchemaGenerator::default().into_root_schema_for::<T>();
    let mut tables = Vec::new();
    let mut open = vec![schema.as_value()];
    while let Some(value) = open.pop() {
        match value {
            serde_json::Value::Object(map) => {
                let requires = map
                    .get("required")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|r| r.iter().any(|n| n.as_str() == Some(field)));
                if let Some(properties) = map
                    .get("properties")
                    .and_then(serde_json::Value::as_object)
                    .filter(|_| requires)
                {
                    tables.push(properties.keys().cloned().collect());
                }
                open.extend(map.values());
            }
            serde_json::Value::Array(items) => open.extend(items),
            _ => {}
        }
    }
    tables
}

/// The names of the fields, of any object schema in `T`'s schema, whose value schema requires
/// `field`: an object schema that requires it, directly or through a `$ref`, `oneOf`, `anyOf`
/// or `allOf`.
pub(crate) fn fields_holding<T: JsonSchema>(field: &str) -> Vec<String> {
    let schema = SchemaGenerator::default().into_root_schema_for::<T>();
    let root = schema.as_value();
    let mut holders = Vec::new();
    let mut open = vec![root];
    while let Some(value) = open.pop() {
        match value {
            serde_json::Value::Object(map) => {
                if let Some(properties) =
                    map.get("properties").and_then(serde_json::Value::as_object)
                {
                    holders.extend(
                        properties
                            .iter()
                            .filter(|(_, value)| requires(root, value, field))
                            .map(|(name, _)| name.clone()),
                    );
                }
                open.extend(map.values());
            }
            serde_json::Value::Array(items) => open.extend(items),
            _ => {}
        }
    }
    holders
}

/// Whether `schema`, a subschema of `root`, is an object schema that requires `field`, directly
/// or through a `$ref` into `root`, `oneOf`, `anyOf` or `allOf`. Each `$ref` is followed once.
fn requires(root: &serde_json::Value, schema: &serde_json::Value, field: &str) -> bool {
    let mut followed = HashSet::new();
    let mut open = vec![schema];
    while let Some(schema) = open.pop() {
        let Some(map) = schema.as_object() else {
            continue;
        };
        if map
            .get("required")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|r| r.iter().any(|n| n.as_str() == Some(field)))
        {
            return true;
        }
        if let Some(reference) = map.get("$ref").and_then(serde_json::Value::as_str)
            && followed.insert(reference)
        {
            open.extend(
                reference
                    .strip_prefix('#')
                    .and_then(|pointer| root.pointer(pointer)),
            );
        }
        for combinator in ["oneOf", "anyOf", "allOf"] {
            open.extend(
                map.get(combinator)
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten(),
            );
        }
    }
    false
}

/// The error [`de::Error::unknown_field`] would give for `key`, with owned names.
fn unknown_field<E: de::Error>(key: &str, expected: &[String]) -> E {
    if expected.is_empty() {
        return E::custom(format_args!("unknown field `{key}`, there are no fields"));
    }
    let names: Vec<String> = expected.iter().map(|n| format!("`{n}`")).collect();
    E::custom(format_args!(
        "unknown field `{key}`, expected one of {}",
        names.join(", ")
    ))
}

impl<'de, T: JsonSchema> Deserialize<'de> for Extensions<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V<T>(PhantomData<fn() -> T>);
        impl<'de, T: JsonSchema> Visitor<'de> for V<T> {
            type Value = Extensions<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("only `x-` extension keys")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Extensions<T>, A::Error> {
                while let Some(key) = map.next_key::<String>()? {
                    if !key.starts_with("x-") {
                        return Err(unknown_field(&key, &members::<T>()));
                    }
                    map.next_value::<IgnoredAny>()?;
                }
                Ok(Extensions::default())
            }
        }
        deserializer.deserialize_map(V(PhantomData))
    }
}

impl<T> Serialize for Extensions<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        serializer.serialize_map(Some(0))?.end()
    }
}

/// A list with at least `MIN` items and no repeats.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UniqueVec<T, const MIN: usize = 0>(Vec<T>);

impl<T: Eq + Hash, const MIN: usize> UniqueVec<T, MIN> {
    /// Wrap items built in code, under the rules a file's list obeys: at least `MIN` items
    /// and no repeats.
    ///
    /// # Errors
    /// The list is shorter than `MIN`, or an item repeats an earlier one.
    pub fn new(items: Vec<T>) -> Result<Self, ValueError> {
        if items.len() < MIN {
            return Err(ValueError::new(
                "list length",
                RulesMessage::UniqueTooShort {
                    count: items.len(),
                    min: MIN,
                }
                .to_string(),
            ));
        }
        if let Some(i) = first_repeat(&items) {
            return Err(ValueError::new(
                "list of unique items",
                RulesMessage::UniqueRepeats { index: i }.to_string(),
            ));
        }
        Ok(Self(items))
    }
}

impl<T, const MIN: usize> UniqueVec<T, MIN> {
    /// The items in file order.
    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }
}

impl<T, const MIN: usize> Deref for UniqueVec<T, MIN> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<'a, T, const MIN: usize> IntoIterator for &'a UniqueVec<T, MIN> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// The index of the first item that repeats an earlier one, in one pass of hash lookups.
fn first_repeat<T: Eq + Hash>(items: &[T]) -> Option<usize> {
    let mut seen: HashSet<&T> = HashSet::with_capacity(items.len());
    items.iter().position(|item| !seen.insert(item))
}

impl<'de, T: Deserialize<'de> + Eq + Hash, const MIN: usize> Deserialize<'de>
    for UniqueVec<T, MIN>
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let items = Vec::<T>::deserialize(deserializer)?;
        if items.len() < MIN {
            return Err(de::Error::custom(
                RulesMessage::ListTooShort {
                    min: MIN,
                    count: items.len(),
                }
                .to_string(),
            ));
        }
        if let Some(i) = first_repeat(&items) {
            return Err(de::Error::custom(
                RulesMessage::ListRepeats { index: i }.to_string(),
            ));
        }
        Ok(Self(items))
    }
}

impl<T: Serialize, const MIN: usize> Serialize for UniqueVec<T, MIN> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<T: JsonSchema, const MIN: usize> JsonSchema for UniqueVec<T, MIN> {
    fn schema_name() -> Cow<'static, str> {
        format!("UniqueArray{MIN}_{}", T::schema_name()).into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = json_schema!({
            "type": "array",
            "items": generator.subschema_for::<T>(),
            "uniqueItems": true,
        });
        if MIN > 0 {
            schema.insert("minItems".into(), MIN.into());
        }
        schema
    }
}

/// Read an optional member that is absent or a real value, never `null`.
pub(crate) fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// An error for a value that breaks a constraint.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {kind}: {value:?}")]
pub struct ValueError {
    kind: &'static str,
    value: String,
}

impl ValueError {
    pub(crate) fn new(kind: &'static str, value: impl Into<String>) -> Self {
        Self {
            kind,
            value: value.into(),
        }
    }
}

/// Define a validated text newtype with a schema `pattern`.
macro_rules! text_newtype {
    ($(#[$meta:meta])* $name:ident, $inline:literal, $description:literal, $kind:literal, $check:expr, $pattern:expr) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// Validate and wrap the text.
            pub fn new(value: impl Into<String>) -> Result<Self, $crate::ext::ValueError> {
                let value = value.into();
                let check: fn(&str) -> bool = $check;
                if check(&value) {
                    Ok(Self(value))
                } else {
                    Err($crate::ext::ValueError::new($kind, value))
                }
            }

            /// The text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = $crate::ext::ValueError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl schemars::JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }

            fn inline_schema() -> bool {
                $inline
            }

            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                let mut schema = schemars::json_schema!({ "type": "string", "pattern": $pattern });
                if !$description.is_empty() {
                    schema.insert("description".into(), $description.into());
                }
                schema
            }
        }
    };
}
pub(crate) use text_newtype;

/// `^[a-z][a-z0-9<separator>]*$`: a lower-case letter, then lower-case letters, digits and the
/// separator.
pub(crate) fn is_slug(s: &str, separator: char) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == separator)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::hash::{Hash, Hasher};

    use serde::Deserialize;

    use super::UniqueVec;

    thread_local! {
        static HASHES: Cell<usize> = const { Cell::new(0) };
        static COMPARES: Cell<usize> = const { Cell::new(0) };
    }

    /// An item that counts every hash and equality call made on it.
    #[derive(Debug, Deserialize)]
    struct Counted(usize);

    impl PartialEq for Counted {
        fn eq(&self, other: &Self) -> bool {
            COMPARES.with(|c| c.set(c.get() + 1));
            self.0 == other.0
        }
    }
    impl Eq for Counted {}
    impl Hash for Counted {
        fn hash<H: Hasher>(&self, state: &mut H) {
            HASHES.with(|c| c.set(c.get() + 1));
            self.0.hash(state);
        }
    }

    /// Deserialize `items` as a unique list and report the hashes and comparisons it cost.
    fn parse(items: &[usize]) -> (Result<UniqueVec<Counted, 1>, String>, usize, usize) {
        let text = serde_json::to_string(items).unwrap();
        HASHES.with(|c| c.set(0));
        COMPARES.with(|c| c.set(0));
        let result = serde_json::from_str(&text).map_err(|e: serde_json::Error| e.to_string());
        (result, HASHES.with(Cell::get), COMPARES.with(Cell::get))
    }

    /// A quadratic scan makes n(n-1)/2 comparisons, 5e9 for 100,000 items. A hash set hashes
    /// each item at most once and compares only on a bucket collision.
    #[test]
    fn deserializing_distinct_items_costs_work_linear_in_the_list() {
        let n = 100_000;
        let items: Vec<usize> = (0..n).collect();
        let (result, hashes, compares) = parse(&items);
        assert_eq!(result.unwrap().len(), n);
        assert!(hashes <= n, "{hashes} hashes for {n} items");
        assert!(compares <= 2 * n, "{compares} comparisons for {n} items");
    }

    #[test]
    fn deserializing_a_repeat_names_the_first_repeated_index() {
        let mut items: Vec<usize> = (0..1_000).collect();
        items.push(7);
        items.push(8);
        let (result, _, _) = parse(&items);
        let err = result.unwrap_err();
        assert!(
            err.contains("items must be unique, item 1000 repeats an earlier one"),
            "{err}"
        );
    }
}
