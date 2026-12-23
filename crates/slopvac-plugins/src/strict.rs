//! Strict JSON parsing for plugin messages.
//!
//! The reader is `slopvac_plugin`'s, the one copy the SDKs share: it rejects what
//! plugin-protocol.md section 2.2 calls invalid in v1 (duplicate object keys, nesting deeper
//! than 64, integers outside ±(2^53-1)) and keeps each out-of-range float apart in an
//! [`Overflow`]. This module renders the rule the core names through the host's registry, so
//! each reason reads as it did before the core existed.

use serde_json::Value;
use slopvac_plugin::{StrictError, StrictRule};

use crate::Refusal;
use crate::messages::trust::{self as messages, StrictPhrase};

pub use slopvac_plugin::{MAX_DEPTH, MAX_SAFE_INTEGER, Overflow};

/// The host's text for a strict-JSON refusal. A rule raised inside `serde_json` reads as the
/// registry's text with the parser's position after it, as `serde_json` itself would print a
/// custom error; a grammar or encoding error keeps the parser's own text.
pub(crate) fn reason(e: &StrictError) -> String {
    match e.unplaced() {
        StrictError::Rule(rule) => rule_text(rule),
        StrictError::Json {
            rule: Some(rule),
            source,
        } => at_position(rule_text(rule), source),
        other => other.to_string(),
    }
}

/// `text` with the position of `source`, in the form `serde_json` gives its own errors.
fn at_position(text: String, source: &serde_json::Error) -> String {
    if source.line() == 0 {
        text
    } else {
        messages::strict_at_position(text, source.line(), source.column())
    }
}

fn rule_text(rule: &StrictRule) -> String {
    match rule {
        StrictRule::IntegerRange { literal } => messages::strict_integer_range(literal),
        StrictRule::Nesting { limit } => messages::strict_nesting(*limit),
        StrictRule::DuplicateKey { key } => messages::strict_duplicate_key(key),
        StrictRule::NonFinite => StrictPhrase::NonFinite.as_static().to_owned(),
        other => other.to_string(),
    }
}

/// The host's refusal of a body: the reason and the JSON Pointer of the value that breaks a v1
/// rule, or an empty pointer for the whole body.
fn refusal(e: &StrictError) -> Refusal {
    Refusal::new(reason(e)).at(e.pointer())
}

/// Parse `bytes` as one strict JSON value, refusing a number that no finite `f64` holds.
///
/// # Errors
/// The reason and its place when the body is not valid JSON or breaks a v1 rule.
pub fn parse(bytes: &[u8]) -> Result<Value, Refusal> {
    slopvac_plugin::parse_strict(bytes).map_err(|e| refusal(&e))
}

/// Parse `bytes` as one strict plugin message, with the places of its out-of-range floats.
///
/// # Errors
/// The reason and its place when the body is not valid JSON or breaks a v1 rule.
pub fn parse_wire(bytes: &[u8]) -> Result<(Value, Overflow), Refusal> {
    slopvac_plugin::parse_wire(bytes).map_err(|e| refusal(&e))
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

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
                .reason
                .contains("duplicate")
        );
        assert!(
            parse(br#"{"x":{"a":1,"a":1}}"#)
                .unwrap_err()
                .reason
                .contains("duplicate")
        );
    }

    #[test]
    fn depth_64_passes_and_65_fails() {
        let ok = format!("{}{}", "[".repeat(64), "]".repeat(64));
        let bad = format!("{}{}", "[".repeat(65), "]".repeat(65));
        assert!(parse(ok.as_bytes()).is_ok());
        assert!(
            parse(bad.as_bytes())
                .unwrap_err()
                .reason
                .contains("nesting")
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
        // Past u64 and i64, serde_json hands these over as a rounded f64.
        for text in [
            "18446744073709551616",
            "-9223372036854775809",
            "100000000000000000000000",
            r#"{"score":[1,-100000000000000000000000]}"#,
        ] {
            let err = parse(text.as_bytes()).unwrap_err();
            assert!(err.reason.contains("outside"), "{text}: {err}");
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
            assert_eq!(overflow.first_read_by(&v, read).is_some(), typed, "{text}");
        }
        // A struct of optional fields cannot take the null placeholder for itself.
        let (v, overflow) = parse_wire(br#"{"x":1e999}"#).unwrap();
        let x = overflow.under("/x");
        assert_eq!(x.first_read_by(&v["x"], read), Some(""));
    }

    #[test]
    fn an_out_of_range_float_does_not_excuse_another_broken_rule() {
        assert!(
            parse_wire(br#"{"a":1e999,"a":2}"#)
                .unwrap_err()
                .reason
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

    /// A rule that fails inside `serde_json` reads as the host's registry text, with the
    /// position the parser gives it.
    #[test]
    fn a_rule_inside_the_parser_is_the_registry_text_at_its_position() {
        let err = slopvac_plugin::parse_strict(br#"{"a":1,"a":2}"#).unwrap_err();
        assert_eq!(
            reason(&err),
            format!(
                "{} at line 1 column 10",
                messages::strict_duplicate_key("a")
            )
        );
    }
}
