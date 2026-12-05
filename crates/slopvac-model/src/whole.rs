//! Readers for integer fields that also take a whole number written with a fraction.
//!
//! JSON Schema's `integer` takes a whole-valued number such as `1.0`, so a document the
//! published schema accepts may write a count or a line that way. Serde's integer readers
//! refuse every float. These readers take an exact whole float and hand it to the target
//! type's own reader as an integer, so the type's checks and wording stay the same.

use std::fmt;
use std::marker::PhantomData;

use serde::de::{self, Deserialize, Deserializer, IntoDeserializer, Visitor};
use thiserror::Error;

/// 2^53 - 1, the largest whole float whose neighbours are whole floats too. A larger float
/// can be the rounded form of another integer, such as 2^53 for 2^53 + 1, so the integer the
/// document wrote is unknown. The literal is exact in `f64`.
const MAX_EXACT: f64 = 9_007_199_254_740_991.0;

/// Read an integer field, taking a whole float such as `1.0` as the integer it names.
pub(crate) fn whole<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    // `deserialize_any`, not a `deserialize_u64` hint: serde's buffered content, which
    // `flatten` uses, refuses a float behind an integer hint before any visitor sees it.
    deserializer.deserialize_any(WholeVisitor(PhantomData))
}

/// Read a member that may be absent but not `null` (see `present`), as [`whole`] reads it.
pub(crate) fn present_whole<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    whole(deserializer).map(Some)
}

/// The integer that `v` names, when `v` is whole, not negative and at most [`MAX_EXACT`].
fn exact_whole(v: f64) -> Option<u64> {
    if v.fract() == 0.0 && (0.0..=MAX_EXACT).contains(&v) {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "v is whole and in 0..=2^53 - 1, so the cast is exact"
        )]
        let n = v as u64;
        Some(n)
    } else {
        None
    }
}

/// Hands each number to `T`'s reader: an exact whole float as an integer, anything else as
/// it came, so `T` accepts and refuses it as it does today.
struct WholeVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for WholeVisitor<T> {
    type Value = T;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // What `T`'s own reader expects, so a value of the wrong type reads the same text.
        match T::deserialize(Expecting) {
            Err(ExpectedText(text)) => f.write_str(&text),
            Ok(_) => Ok(()),
        }
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<T, E> {
        T::deserialize(v.into_deserializer())
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<T, E> {
        T::deserialize(v.into_deserializer())
    }

    fn visit_u128<E: de::Error>(self, v: u128) -> Result<T, E> {
        T::deserialize(v.into_deserializer())
    }

    fn visit_i128<E: de::Error>(self, v: i128) -> Result<T, E> {
        T::deserialize(v.into_deserializer())
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<T, E> {
        match exact_whole(v) {
            Some(n) => T::deserialize(n.into_deserializer()),
            None => T::deserialize(v.into_deserializer()),
        }
    }
}

/// A reader that holds no value. It only reports what its visitor expects, which
/// [`WholeVisitor::expecting`] passes on.
struct Expecting;

/// What a visitor expects, as its own `expecting` writes it.
#[derive(Debug, Error)]
#[error("{0}")]
struct ExpectedText(String);

impl de::Error for ExpectedText {
    fn custom<M: fmt::Display>(msg: M) -> Self {
        Self(msg.to_string())
    }
}

impl<'de> Deserializer<'de> for Expecting {
    type Error = ExpectedText;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ExpectedText> {
        Err(ExpectedText((&visitor as &dyn de::Expected).to_string()))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct newtype_struct seq tuple tuple_struct map struct enum
        identifier ignored_any
    }
}
