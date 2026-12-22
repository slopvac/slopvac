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

/// The key of the object that stands for a fractional or exponent number that no finite `f64`
/// holds, such as `1e999`. The object holds the number as written. It fits no field the typed
/// layer reads, number or string, so it invalidates the one entry that holds it and not the
/// message (plugin-protocol.md, section 2.2); the scorer reads it as a non-finite score.
pub const OUT_OF_RANGE: &str = "slopvac-number-out-of-range";

/// Parse `bytes` as one strict JSON value.
///
/// The JSON grammar is `serde_json`'s: each value is first read as its literal text, so a
/// number keeps the form it was written in until it is converted. A fractional or exponent
/// number that no finite `f64` holds becomes an object under [`OUT_OF_RANGE`], and every other
/// rule stays strict.
///
/// # Errors
/// Returns the reason as text when the body is not valid JSON or breaks a v1 rule.
pub fn parse(bytes: &[u8]) -> Result<Value, String> {
    // One pass decides almost every message. It gives up on a number whose literal it cannot
    // see, and on any error, and then the literal reading below decides, errors included.
    fast(bytes).or_else(|_| {
        let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
        let raw: &RawValue = serde_json::from_str(text).map_err(|e| e.to_string())?;
        value(raw, 0)
    })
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

/// Whether the value is the stand-in for an out-of-range number.
#[must_use]
pub fn is_out_of_range(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|o| o.len() == 1 && o.contains_key(OUT_OF_RANGE))
}

/// Whether `value` holds the stand-in for an out-of-range number at any depth. A typed
/// reader refuses such a value before it decodes it, so a struct whose fields are all
/// optional cannot take the stand-in object for itself.
#[must_use]
pub fn holds_out_of_range(value: &Value) -> bool {
    match value {
        Value::Object(o) => is_out_of_range(value) || o.values().any(holds_out_of_range),
        Value::Array(a) => a.iter().any(holds_out_of_range),
        _ => false,
    }
}

/// One value of a document that already lexed, at container depth `depth`.
fn value(raw: &RawValue, depth: usize) -> Result<Value, String> {
    let text = raw.get();
    match text.as_bytes().first() {
        Some(b'{') => {
            let depth = enter(depth)?;
            let Entries(entries) = serde_json::from_str(text).map_err(|e| e.to_string())?;
            let mut out = Map::new();
            for (key, item) in entries {
                out.insert(key, value(item, depth)?);
            }
            Ok(Value::Object(out))
        }
        Some(b'[') => {
            let depth = enter(depth)?;
            let items: Vec<&RawValue> = serde_json::from_str(text).map_err(|e| e.to_string())?;
            items
                .into_iter()
                .map(|item| value(item, depth))
                .collect::<Result<_, _>>()
                .map(Value::Array)
        }
        Some(b'-' | b'0'..=b'9') => number(text),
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
/// fractional or exponent literal fails to convert only when no finite `f64` holds it.
#[expect(clippy::cast_precision_loss, reason = "2^53 - 1 is exact in f64")]
fn number(text: &str) -> Result<Value, String> {
    let integer = !text.contains(['.', 'e', 'E']);
    let converted = serde_json::from_str::<Number>(text);
    if integer {
        return match converted {
            // Every integer past 2^53 - 1 converts to an f64 of at least 2^53, and `-0` to 0.
            Ok(n)
                if n.as_f64()
                    .is_some_and(|v| v.abs() <= MAX_SAFE_INTEGER as f64) =>
            {
                Ok(Value::Number(n))
            }
            _ => Err(messages::strict_integer_range(text)),
        };
    }
    Ok(converted.map_or_else(
        |_| Value::Object(Map::from_iter([(OUT_OF_RANGE.to_owned(), text.into())])),
        Value::Number,
    ))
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
    fn an_out_of_range_float_keeps_its_literal_and_is_neither_number_nor_string() {
        let v = parse(br#"{"a":[1e999,-1.5e999,2.5,"1e999"]}"#).unwrap();
        for (i, literal) in [(0, "1e999"), (1, "-1.5e999")] {
            assert!(is_out_of_range(&v["a"][i]), "{v}");
            assert_eq!(v["a"][i][OUT_OF_RANGE], literal);
            assert!(serde_json::from_value::<f64>(v["a"][i].clone()).is_err());
            assert!(serde_json::from_value::<String>(v["a"][i].clone()).is_err());
        }
        assert_eq!(v["a"][2], 2.5);
        assert_eq!(v["a"][3], "1e999");
    }

    #[test]
    fn an_out_of_range_float_does_not_excuse_another_broken_rule() {
        assert!(
            parse(br#"{"a":1e999,"a":2}"#)
                .unwrap_err()
                .contains("duplicate")
        );
        assert!(parse(b"[1e999,9007199254740992]").is_err());
        // JSON number grammar, not Rust's float grammar, decides what is a number.
        for text in [
            "01e999",
            "[1e999,01e999]",
            "[1e999,+1]",
            "[1e999,.5]",
            "[1e999,1.]",
            "1e999x",
        ] {
            assert!(parse(text.as_bytes()).is_err(), "{text}");
        }
    }

    #[test]
    fn the_one_pass_reading_and_the_literal_reading_agree() {
        for text in [
            r#"{"a":[1,-2,2.5,1.0,1e2,-0,0.0,1e-999,9007199254740991,"x",null,true,{}]}"#,
            "[1e300,-1e300,1.5e16]",
        ] {
            let raw: &RawValue = serde_json::from_str(text).unwrap();
            assert_eq!(
                parse(text.as_bytes()).unwrap(),
                value(raw, 0).unwrap(),
                "{text}"
            );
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
