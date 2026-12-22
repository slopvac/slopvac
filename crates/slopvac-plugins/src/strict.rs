//! Strict JSON parsing for plugin messages.
//!
//! Rejects what plugin-protocol.md section 2.2 calls invalid in v1: duplicate
//! object keys, nesting deeper than 64 and integers outside ±(2^53-1).
//! `serde_json` owns the grammar, number syntax included.
//! Whether a number must be an integer is left to the typed layer: `serde`
//! refuses `1.0` and `1e2` for an integer field.

use std::collections::HashSet;
use std::fmt;

use std::marker::PhantomData;

use serde::Deserialize;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;
use serde_json::{Map, Number, Value};

use crate::messages::trust::{self as messages, StrictPhrase};

/// Largest integer that every JSON reader keeps exact.
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
/// Deepest container nesting a reader accepts.
pub const MAX_DEPTH: usize = 64;

/// Where a message held a fractional or exponent number that no finite `f64` holds, such as
/// `1e999`: one JSON pointer (RFC 6901) for each such number. [`parse_wire`] puts a `null` in
/// the value at each of these places and keeps the places here, apart from the value, so no
/// JSON a plugin writes can pass for one.
///
/// Such a number invalidates the one entry whose typed reader reads it, and not the message;
/// in an extension field, which no reader reads, it is ignored (plugin-protocol.md, section
/// 2.2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overflow(Vec<String>);

impl Overflow {
    /// Whether the message held no such number.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The pointers, in the order the numbers were written.
    #[must_use]
    pub fn pointers(&self) -> &[String] {
        &self.0
    }

    /// The places at or below `prefix`, a JSON pointer, made relative to it.
    #[must_use]
    pub fn under(&self, prefix: &str) -> Self {
        Self(
            self.0
                .iter()
                .filter_map(|p| p.strip_prefix(prefix))
                .filter(|rest| rest.is_empty() || rest.starts_with('/'))
                .map(str::to_owned)
                .collect(),
        )
    }

    /// Whether `read` reads one of these places in `value`.
    ///
    /// A typed reader takes either a number or a string at each place it reads, never both,
    /// and a reader of anything else takes neither. So a place where `read` refuses `0` or
    /// `"x"` is one it reads; a place where it takes both is one it ignores.
    pub fn is_read_by<T, E>(&self, value: &Value, read: impl Fn(&Value) -> Result<T, E>) -> bool {
        self.0.iter().any(|p| {
            [Value::from(0), Value::from("x")].into_iter().any(|probe| {
                let mut v = value.clone();
                if let Some(slot) = v.pointer_mut(p) {
                    *slot = probe;
                }
                read(&v).is_err()
            })
        })
    }
}

/// Parse `bytes` as one strict JSON value, refusing a number that no finite `f64` holds.
///
/// # Errors
/// Returns the reason as text when the body is not valid JSON or breaks a v1 rule.
pub fn parse(bytes: &[u8]) -> Result<Value, String> {
    let (value, overflow) = parse_wire(bytes)?;
    if overflow.is_empty() {
        Ok(value)
    } else {
        Err(StrictPhrase::NonFinite.as_static().to_owned())
    }
}

/// Parse `bytes` as one strict plugin message.
///
/// The JSON grammar is `serde_json`'s: each value is first read as its literal text, so a
/// number keeps the form it was written in until it is converted. A fractional or exponent
/// number that no finite `f64` holds becomes `null`, and its place goes in the [`Overflow`];
/// every other rule stays strict.
///
/// # Errors
/// Returns the reason as text when the body is not valid JSON or breaks a v1 rule.
pub fn parse_wire(bytes: &[u8]) -> Result<(Value, Overflow), String> {
    // One pass decides almost every message. It gives up on a number whose literal it cannot
    // see, and on any error, and then the literal reading below decides, errors included.
    if let Ok(value) = fast(bytes) {
        return Ok((value, Overflow::default()));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let raw: &RawValue = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut overflow = Vec::new();
    let value = value(raw, 0, &mut String::new(), &mut overflow)?;
    Ok((value, Overflow(overflow)))
}

/// One pass over `bytes` with the same rules. It fails where only the literal can decide: a
/// number that no finite `f64` holds, and a whole `f64` past ±(2^53-1), which `serde_json`
/// also gives for an integer literal past the 64-bit range.
fn fast(bytes: &[u8]) -> Result<Value, String> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let value = Fast { depth: 0 }
        .deserialize(&mut de)
        .map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(value)
}

/// One value of a document that already lexed, at container depth `depth` and JSON pointer
/// `at`. Each out-of-range number adds its pointer to `overflow`.
fn value(
    raw: &RawValue,
    depth: usize,
    at: &mut String,
    overflow: &mut Vec<String>,
) -> Result<Value, String> {
    let text = raw.get();
    let len = at.len();
    match text.as_bytes().first() {
        Some(b'{') => {
            let depth = enter(depth)?;
            let Entries(entries) = serde_json::from_str(text).map_err(|e| e.to_string())?;
            let mut out = Map::new();
            for (key, item) in entries {
                at.push('/');
                at.push_str(&key.replace('~', "~0").replace('/', "~1"));
                let v = value(item, depth, at, overflow)?;
                at.truncate(len);
                out.insert(key, v);
            }
            Ok(Value::Object(out))
        }
        Some(b'[') => {
            let depth = enter(depth)?;
            let items: Vec<&RawValue> = serde_json::from_str(text).map_err(|e| e.to_string())?;
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.into_iter().enumerate() {
                at.push('/');
                at.push_str(&i.to_string());
                out.push(value(item, depth, at, overflow)?);
                at.truncate(len);
            }
            Ok(Value::Array(out))
        }
        Some(b'-' | b'0'..=b'9') => Ok(number(text)?.unwrap_or_else(|| {
            overflow.push(at.clone());
            Value::Null
        })),
        _ => serde_json::from_str(text).map_err(|e| e.to_string()),
    }
}

fn enter(depth: usize) -> Result<usize, String> {
    let depth = depth + 1;
    if depth > MAX_DEPTH {
        return Err(messages::strict_nesting(MAX_DEPTH));
    }
    Ok(depth)
}

/// A number literal that already lexed as JSON.
///
/// An integer literal, one with no fraction or exponent, must lie within ±(2^53-1):
/// `serde_json` rounds one past the 64-bit range to an `f64`, so the literal decides. A
/// fractional or exponent literal fails to convert only when no finite `f64` holds it, and
/// is then `None`.
#[expect(clippy::cast_precision_loss, reason = "2^53 - 1 is exact in f64")]
fn number(text: &str) -> Result<Option<Value>, String> {
    let integer = !text.contains(['.', 'e', 'E']);
    let converted = serde_json::from_str::<Number>(text);
    if integer {
        return match converted {
            // Every integer past 2^53 - 1 converts to an f64 of at least 2^53, and `-0` to 0.
            Ok(n)
                if n.as_f64()
                    .is_some_and(|v| v.abs() <= MAX_SAFE_INTEGER as f64) =>
            {
                Ok(Some(Value::Number(n)))
            }
            _ => Err(messages::strict_integer_range(text)),
        };
    }
    Ok(converted.ok().map(Value::Number))
}

struct Fast {
    depth: usize,
}

impl<'de> DeserializeSeed<'de> for Fast {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(FastVisitor { depth: self.depth })
    }
}

struct FastVisitor {
    depth: usize,
}

impl<'de> Visitor<'de> for FastVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(StrictPhrase::Expecting.as_static())
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        if v.unsigned_abs() > MAX_SAFE_INTEGER {
            return Err(E::custom(messages::strict_integer_range(&v.to_string())));
        }
        Ok(Value::Number(v.into()))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        if v > MAX_SAFE_INTEGER {
            return Err(E::custom(messages::strict_integer_range(&v.to_string())));
        }
        Ok(Value::Number(v.into()))
    }

    #[expect(clippy::cast_precision_loss, reason = "2^53 - 1 is exact in f64")]
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        if v.fract() == 0.0 && v.abs() > MAX_SAFE_INTEGER as f64 {
            return Err(E::custom(StrictPhrase::NonFinite.as_static()));
        }
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom(StrictPhrase::NonFinite.as_static()))
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let depth = enter(self.depth).map_err(de::Error::custom)?;
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(Fast { depth })? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let depth = enter(self.depth).map_err(de::Error::custom)?;
        let mut seen = HashSet::new();
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key.clone()) {
                return Err(de::Error::custom(messages::strict_duplicate_key(&key)));
            }
            out.insert(key, map.next_value_seed(Fast { depth })?);
        }
        Ok(Value::Object(out))
    }
}

/// The members of one object in written order, refusing a repeated key.
struct Entries<'a>(Vec<(String, &'a RawValue)>);

impl<'de: 'a, 'a> Deserialize<'de> for Entries<'a> {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_map(EntriesVisitor(PhantomData))
    }
}

struct EntriesVisitor<'a>(PhantomData<&'a ()>);

impl<'de: 'a, 'a> Visitor<'de> for EntriesVisitor<'a> {
    type Value = Entries<'a>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(StrictPhrase::Expecting.as_static())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key.clone()) {
                return Err(de::Error::custom(messages::strict_duplicate_key(&key)));
            }
            out.push((key, map.next_value()?));
        }
        Ok(Entries(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_object() {
        let v = parse(br#"{"a":[1,2.5,"x",null,true]}"#).unwrap();
        assert_eq!(v["a"][0], 1);
        assert_eq!(v["a"][1], 2.5);
    }

    #[test]
    fn rejects_duplicate_keys_at_any_depth() {
        assert!(
            parse(br#"{"a":1,"a":2}"#)
                .unwrap_err()
                .contains("duplicate")
        );
        assert!(
            parse(br#"{"x":{"a":1,"a":1}}"#)
                .unwrap_err()
                .contains("duplicate")
        );
    }

    #[test]
    fn depth_64_passes_and_65_fails() {
        let ok = format!("{}{}", "[".repeat(64), "]".repeat(64));
        let bad = format!("{}{}", "[".repeat(65), "]".repeat(65));
        assert!(parse(ok.as_bytes()).is_ok());
        assert!(parse(bad.as_bytes()).unwrap_err().contains("nesting"));
    }

    #[test]
    fn integer_bounds_are_2_pow_53_minus_1() {
        assert!(parse(b"9007199254740991").is_ok());
        assert!(parse(b"-9007199254740991").is_ok());
        assert!(parse(b"9007199254740992").is_err());
        assert!(parse(b"-9007199254740992").is_err());
    }

    #[test]
    fn integer_literals_past_the_64_bit_range_are_rejected_not_rounded() {
        // Past u64 and i64, serde_json hands these over as a rounded f64.
        for text in [
            "18446744073709551616",
            "-9223372036854775809",
            "100000000000000000000000",
            r#"{"score":[1,-100000000000000000000000]}"#,
        ] {
            let err = parse(text.as_bytes()).unwrap_err();
            assert!(err.contains("outside"), "{text}: {err}");
        }
    }

    #[test]
    fn large_floats_and_digits_inside_strings_are_not_integer_literals() {
        for text in [
            "100000000000000000000000.0",
            "1e300",
            r#""100000000000000000000000""#,
            r#"{"a\"100000000000000000000000":1}"#,
        ] {
            assert!(parse(text.as_bytes()).is_ok(), "{text}");
        }
    }

    #[test]
    fn an_out_of_range_float_is_null_with_its_place_kept_apart() {
        let (v, overflow) =
            parse_wire(br#"{"a":[1e999,-1.5e999,2.5,"1e999"],"b/~":{"c":1e999}}"#).unwrap();
        assert_eq!(overflow.pointers(), ["/a/0", "/a/1", "/b~1~0/c"]);
        assert_eq!(v["a"], serde_json::json!([null, null, 2.5, "1e999"]));
        assert_eq!(overflow.under("/a").pointers(), ["/0", "/1"]);
        assert!(overflow.under("/b").is_empty());
        // The reader that only the literal can serve refuses it outright.
        assert!(parse(b"[1e999]").is_err());
    }

    #[test]
    fn an_object_shaped_like_a_marker_is_data() {
        let text = br#"{"slopvac-number-out-of-range":"1e999"}"#;
        let (v, overflow) = parse_wire(text).unwrap();
        assert!(overflow.is_empty());
        assert_eq!(v["slopvac-number-out-of-range"], "1e999");
    }

    #[test]
    fn a_place_counts_as_read_only_where_the_reader_types_it() {
        #[derive(Deserialize)]
        struct Loose {
            #[serde(default)]
            _a: Option<u32>,
        }
        let read = |v: &Value| serde_json::from_value::<Loose>(v.clone());
        for (text, typed) in [
            (r#"{"_a":1e999}"#, true),
            (r#"{"x":1e999}"#, false),
            (r#"{"x":{"deep":[1e999]}}"#, false),
        ] {
            let (v, overflow) = parse_wire(text.as_bytes()).unwrap();
            assert_eq!(overflow.is_read_by(&v, read), typed, "{text}");
        }
        // A struct of optional fields cannot take the null placeholder for itself.
        let (v, overflow) = parse_wire(br#"{"x":1e999}"#).unwrap();
        let x = overflow.under("/x");
        assert!(x.is_read_by(&v["x"], read));
    }

    #[test]
    fn an_out_of_range_float_does_not_excuse_another_broken_rule() {
        assert!(
            parse_wire(br#"{"a":1e999,"a":2}"#)
                .unwrap_err()
                .contains("duplicate")
        );
        assert!(parse_wire(b"[1e999,9007199254740992]").is_err());
        // JSON number grammar, not Rust's float grammar, decides what is a number.
        for text in [
            "01e999",
            "[1e999,01e999]",
            "[1e999,+1]",
            "[1e999,.5]",
            "[1e999,1.]",
            "1e999x",
        ] {
            assert!(parse_wire(text.as_bytes()).is_err(), "{text}");
        }
    }

    #[test]
    fn the_one_pass_reading_and_the_literal_reading_agree() {
        for text in [
            r#"{"a":[1,-2,2.5,1.0,1e2,-0,0.0,1e-999,9007199254740991,"x",null,true,{}]}"#,
            "[1e300,-1e300,1.5e16]",
        ] {
            let raw: &RawValue = serde_json::from_str(text).unwrap();
            let mut overflow = Vec::new();
            assert_eq!(
                parse(text.as_bytes()).unwrap(),
                value(raw, 0, &mut String::new(), &mut overflow).unwrap(),
                "{text}"
            );
            assert!(overflow.is_empty(), "{text}");
        }
        // A whole float past 2^53 is left to the literal: here it is a float, so it stays.
        assert!(fast(b"1e20").is_err());
        assert!(parse(b"1e20").unwrap().is_f64());
    }

    #[test]
    fn a_top_level_array_parses_and_is_left_to_the_envelope_check() {
        assert!(parse(b"[]").unwrap().is_array());
    }

    #[test]
    fn fractional_and_exponent_forms_are_not_integers() {
        for text in ["1.0", "1e2", "-1.0", "1E2"] {
            let v = parse(text.as_bytes()).unwrap();
            assert_eq!(v.as_u64(), None, "{text}");
            assert_eq!(v.as_i64(), None, "{text}");
            assert!(serde_json::from_value::<u64>(v).is_err(), "{text}");
        }
    }

    #[test]
    fn rejects_trailing_data_and_bad_json() {
        assert!(parse(b"{} x").is_err());
        assert!(parse(b"{").is_err());
    }
}
