//! Strict JSON parsing for plugin messages.
//!
//! Rejects what plugin-protocol.md section 2.2 calls invalid in v1: duplicate object keys,
//! nesting deeper than 64 and integers outside ±(2^53-1). `serde_json` owns the grammar,
//! number syntax included. Whether a number must be an integer is left to the typed layer:
//! `serde` refuses `1.0` and `1e2` for an integer field.

use std::collections::HashSet;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;
use serde_json::{Map, Number, Value};
use thiserror::Error;

/// Largest integer that every JSON reader keeps exact.
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
/// Deepest container nesting a reader accepts.
pub const MAX_DEPTH: usize = 64;

/// Which v1 rule a body breaks, beyond the JSON grammar.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum StrictRule {
    /// An integer literal lies outside ±(2^53-1).
    #[error("integer {literal} outside ±(2^53-1)")]
    IntegerRange {
        /// The literal as written.
        literal: String,
    },
    /// Containers nest deeper than `limit`.
    #[error("nesting deeper than {limit}")]
    Nesting {
        /// The limit, [`MAX_DEPTH`].
        limit: usize,
    },
    /// An object repeats a key.
    #[error("duplicate key `{key}`")]
    DuplicateKey {
        /// The repeated key.
        key: String,
    },
    /// A number that no finite `f64` holds, where only a finite one is allowed.
    #[error("non-finite number")]
    NonFinite,
}

/// Why a body is not one strict JSON value.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum StrictError {
    /// The body is not UTF-8.
    #[error(transparent)]
    Utf8(#[from] std::str::Utf8Error),
    /// `serde_json` refused the body. `rule` is the v1 rule when the refusal is one of ours,
    /// raised inside the parser so the error keeps its position.
    #[error("{source}")]
    Json {
        /// The v1 rule, when the refusal is not a grammar error.
        rule: Option<StrictRule>,
        /// The parser's error, with its position.
        #[source]
        source: serde_json::Error,
    },
    /// A v1 rule, found outside the parser.
    #[error(transparent)]
    Rule(#[from] StrictRule),
    /// A v1 rule broken by the value at `pointer`, a JSON Pointer (RFC 6901) into the body.
    #[error("{error}")]
    At {
        /// Where: the number out of range, the object that repeats a key, or the container
        /// one level too deep.
        pointer: String,
        /// The refusal there.
        error: Box<StrictError>,
    },
}

impl StrictError {
    /// The v1 rule the body breaks, or `None` for a grammar or encoding error.
    #[must_use]
    pub fn rule(&self) -> Option<&StrictRule> {
        match self {
            Self::Json { rule, .. } => rule.as_ref(),
            Self::Rule(rule) => Some(rule),
            Self::At { error, .. } => error.rule(),
            Self::Utf8(_) => None,
        }
    }

    /// The JSON Pointer of the value that breaks a v1 rule, or `""` for the whole body: a
    /// grammar or encoding error, or a rule found outside one value.
    #[must_use]
    pub fn pointer(&self) -> &str {
        match self {
            Self::At { pointer, .. } => pointer,
            _ => "",
        }
    }

    /// The refusal without its place.
    #[must_use]
    pub fn unplaced(&self) -> &Self {
        match self {
            Self::At { error, .. } => error.unplaced(),
            other => other,
        }
    }

    fn at(self, pointer: &str) -> Self {
        Self::At {
            pointer: pointer.to_owned(),
            error: Box::new(self),
        }
    }
}

impl From<serde_json::Error> for StrictError {
    fn from(source: serde_json::Error) -> Self {
        Self::Json { rule: None, source }
    }
}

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

    /// The first of these places that `read` reads in `value`, relative to it: where a
    /// non-finite number sits that the reader would take.
    ///
    /// A place counts as read only when changing its value changes what `read` returns. The
    /// place holds `null` in `value`; a typed reader takes either a number or a string at each
    /// place it reads, never both, so a place where `0` or `"x"` gives a result other than the
    /// `null` one is a place `read` reads. A place where all three give the same result,
    /// accepted or refused, is one it ignores: a refusal caused elsewhere in `value` stays the
    /// ordinary typed error and does not name this place.
    pub fn first_read_by<T, E: std::fmt::Debug>(
        &self,
        value: &Value,
        read: impl Fn(&Value) -> Result<T, E>,
    ) -> Option<&str> {
        let outcome = |v: &Value| read(v).map(drop).map_err(|e| format!("{e:?}"));
        let baseline = outcome(value);
        self.0.iter().map(String::as_str).find(|p| {
            [Value::from(0), Value::from("x")].into_iter().any(|probe| {
                let mut v = value.clone();
                if let Some(slot) = v.pointer_mut(p) {
                    *slot = probe;
                }
                outcome(&v) != baseline
            })
        })
    }
}

/// Parse `bytes` as one strict JSON value, refusing a number that no finite `f64` holds.
///
/// # Errors
/// The reason when the body is not valid JSON or breaks a v1 rule.
pub fn parse(bytes: &[u8]) -> Result<Value, StrictError> {
    let (value, overflow) = parse_wire(bytes)?;
    if overflow.is_empty() {
        Ok(value)
    } else {
        Err(StrictRule::NonFinite.into())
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
/// The reason when the body is not valid JSON or breaks a v1 rule.
pub fn parse_wire(bytes: &[u8]) -> Result<(Value, Overflow), StrictError> {
    // One pass decides almost every message. It gives up on a number whose literal it cannot
    // see, and on any error, and then the literal reading below decides, errors included.
    if let Some(value) = fast(bytes) {
        return Ok((value, Overflow::default()));
    }
    let text = std::str::from_utf8(bytes)?;
    let raw: &RawValue = serde_json::from_str(text)?;
    let mut overflow = Vec::new();
    let value = value(raw, 0, &mut String::new(), &mut overflow)?;
    Ok((value, Overflow(overflow)))
}

/// One pass over `bytes` with the same rules. It gives up where only the literal can decide: a
/// number that no finite `f64` holds, and a whole `f64` past ±(2^53-1), which `serde_json`
/// also gives for an integer literal past the 64-bit range. It also gives up on every error,
/// which the literal reading then reports.
fn fast(bytes: &[u8]) -> Option<Value> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let value = Fast { depth: 0 }.deserialize(&mut de).ok()?;
    de.end().ok()?;
    Some(value)
}

/// One value of a document that already lexed, at container depth `depth` and JSON pointer
/// `at`. Each out-of-range number adds its pointer to `overflow`.
fn value(
    raw: &RawValue,
    depth: usize,
    at: &mut String,
    overflow: &mut Vec<String>,
) -> Result<Value, StrictError> {
    let text = raw.get();
    let len = at.len();
    match text.as_bytes().first() {
        Some(b'{') => {
            let depth = enter(depth).map_err(|e| StrictError::from(e).at(at))?;
            let seen = std::cell::RefCell::new(None);
            let Entries(entries) = Entries::read(text, &seen).map_err(|e| e.at(at))?;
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
            let depth = enter(depth).map_err(|e| StrictError::from(e).at(at))?;
            let items: Vec<&RawValue> = serde_json::from_str(text)?;
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.into_iter().enumerate() {
                at.push('/');
                at.push_str(&i.to_string());
                out.push(value(item, depth, at, overflow)?);
                at.truncate(len);
            }
            Ok(Value::Array(out))
        }
        Some(b'-' | b'0'..=b'9') => Ok(number(text)
            .map_err(|e| StrictError::from(e).at(at))?
            .unwrap_or_else(|| {
                overflow.push(at.clone());
                Value::Null
            })),
        _ => Ok(serde_json::from_str(text)?),
    }
}

fn enter(depth: usize) -> Result<usize, StrictRule> {
    let depth = depth + 1;
    if depth > MAX_DEPTH {
        return Err(StrictRule::Nesting { limit: MAX_DEPTH });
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
fn number(text: &str) -> Result<Option<Value>, StrictRule> {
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
            _ => Err(StrictRule::IntegerRange {
                literal: text.to_owned(),
            }),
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

/// What a visitor says it expects. `serde_json` never shows it for these visitors: every JSON
/// value is one they take.
const EXPECTING: &str = "a JSON value";

impl<'de> Visitor<'de> for FastVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(EXPECTING)
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        if v.unsigned_abs() > MAX_SAFE_INTEGER {
            return Err(E::custom(StrictRule::IntegerRange {
                literal: v.to_string(),
            }));
        }
        Ok(Value::Number(v.into()))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        if v > MAX_SAFE_INTEGER {
            return Err(E::custom(StrictRule::IntegerRange {
                literal: v.to_string(),
            }));
        }
        Ok(Value::Number(v.into()))
    }

    #[expect(clippy::cast_precision_loss, reason = "2^53 - 1 is exact in f64")]
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        if v.fract() == 0.0 && v.abs() > MAX_SAFE_INTEGER as f64 {
            return Err(E::custom(StrictRule::NonFinite));
        }
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom(StrictRule::NonFinite))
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
                return Err(de::Error::custom(StrictRule::DuplicateKey { key }));
            }
            out.insert(key, map.next_value_seed(Fast { depth })?);
        }
        Ok(Value::Object(out))
    }
}

/// The members of one object in written order, refusing a repeated key.
struct Entries<'a>(Vec<(String, &'a RawValue)>);

impl<'a> Entries<'a> {
    /// Read the object `text`. A repeated key fails inside the parser, so the error keeps its
    /// position, and the rule goes back through `rule`, since serde's custom errors are text.
    fn read(
        text: &'a str,
        rule: &std::cell::RefCell<Option<StrictRule>>,
    ) -> Result<Self, StrictError> {
        let mut de = serde_json::Deserializer::from_str(text);
        let read = de::Deserializer::deserialize_map(&mut de, EntriesVisitor(rule, PhantomData))
            .and_then(|entries| de.end().map(|()| entries));
        read.map_err(|source| StrictError::Json {
            rule: rule.borrow_mut().take(),
            source,
        })
    }
}

struct EntriesVisitor<'r, 'a>(
    &'r std::cell::RefCell<Option<StrictRule>>,
    PhantomData<&'a ()>,
);

impl<'de: 'a, 'a> Visitor<'de> for EntriesVisitor<'_, 'a> {
    type Value = Entries<'a>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(EXPECTING)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key.clone()) {
                let rule = StrictRule::DuplicateKey { key };
                let err = de::Error::custom(&rule);
                *self.0.borrow_mut() = Some(rule);
                return Err(err);
            }
            out.push((key, map.next_value()?));
        }
        Ok(Entries(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(r: Result<Value, StrictError>) -> Option<StrictRule> {
        r.err().and_then(|e| e.rule().cloned())
    }

    #[test]
    fn accepts_plain_object() {
        let v = parse(br#"{"a":[1,2.5,"x",null,true]}"#).unwrap();
        assert_eq!(v["a"][0], 1);
        assert_eq!(v["a"][1], 2.5);
    }

    #[test]
    fn rejects_duplicate_keys_at_any_depth() {
        for text in [r#"{"a":1,"a":2}"#, r#"{"x":{"a":1,"a":1}}"#] {
            assert_eq!(
                rule(parse(text.as_bytes())),
                Some(StrictRule::DuplicateKey { key: "a".into() }),
                "{text}"
            );
        }
    }

    #[test]
    fn a_duplicate_key_keeps_its_position() {
        let err = parse(br#"{"a":1,"a":2}"#).unwrap_err();
        let StrictError::Json { source, .. } = err.unplaced() else {
            panic!("{err:?}");
        };
        assert_eq!((source.line(), source.column()), (1, 10));
    }

    /// A broken rule names the value that breaks it: the number, the object that repeats a
    /// key, the container one level too deep. A key is escaped as RFC 6901 says.
    #[rstest::rstest]
    #[case::integer(r#"{"error":{"code":-9007199254740992}}"#, "/error/code")]
    #[case::element(r#"{"a":[1,9007199254740992]}"#, "/a/1")]
    #[case::escaped_key(r#"{"a/b~":{"c":9007199254740992}}"#, "/a~1b~0/c")]
    #[case::duplicate(r#"{"x":{"a":1,"a":2}}"#, "/x")]
    #[case::root_duplicate(r#"{"a":1,"a":2}"#, "")]
    #[case::root_integer("9007199254740992", "")]
    fn a_broken_rule_names_its_place(#[case] text: &str, #[case] pointer: &str) {
        let err = parse(text.as_bytes()).unwrap_err();

        assert_eq!(err.pointer(), pointer, "{err}");
    }

    #[test]
    fn depth_65_names_the_container_past_the_limit() {
        let bad = format!("{}{}", "[".repeat(65), "]".repeat(65));
        let err = parse(bad.as_bytes()).unwrap_err();

        assert_eq!(err.pointer(), "/0".repeat(64));
    }

    #[test]
    fn depth_64_passes_and_65_fails() {
        let ok = format!("{}{}", "[".repeat(64), "]".repeat(64));
        let bad = format!("{}{}", "[".repeat(65), "]".repeat(65));
        assert!(parse(ok.as_bytes()).is_ok());
        assert_eq!(
            rule(parse(bad.as_bytes())),
            Some(StrictRule::Nesting { limit: MAX_DEPTH })
        );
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
        for text in [
            "18446744073709551616",
            "-9223372036854775809",
            r#"{"score":[1,-100000000000000000000000]}"#,
        ] {
            assert!(
                matches!(
                    rule(parse(text.as_bytes())),
                    Some(StrictRule::IntegerRange { .. })
                ),
                "{text}"
            );
        }
    }

    #[test]
    fn an_out_of_range_float_is_null_with_its_place_kept_apart() {
        let (v, overflow) =
            parse_wire(br#"{"a":[1e999,-1.5e999,2.5,"1e999"],"b/~":{"c":1e999}}"#).unwrap();
        assert_eq!(overflow.pointers(), ["/a/0", "/a/1", "/b~1~0/c"]);
        assert_eq!(v["a"][0], Value::Null);
        assert_eq!(overflow.under("/a").pointers(), ["/0", "/1"]);
        assert!(overflow.under("/b").is_empty());
        assert_eq!(rule(parse(b"[1e999]")), Some(StrictRule::NonFinite));
    }

    #[test]
    fn grammar_errors_carry_no_rule() {
        for text in ["{} x", "{", "01e999", "[1e999,+1]"] {
            let err = parse_wire(text.as_bytes()).unwrap_err();
            assert!(err.rule().is_none(), "{text}: {err:?}");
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
        assert!(fast(b"1e20").is_none());
        assert!(parse(b"1e20").unwrap().is_f64());
    }
}
