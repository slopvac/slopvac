//! The JSON-RPC envelope of a message and the checks that every reply shares: the error object,
//! the id echo of a batch, span bounds and out-of-range numbers (plugin-protocol.md sections 2,
//! 5.2, 5.3 and 5.4).
//!
//! The per-hook validators of each result shape live in [`hooks`](crate::hooks).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::hooks::PathError;
use crate::limits::MAX_REQUEST_ID;
use crate::output_rule::OutputRule;
use crate::strict::Overflow;

/// Why a message breaks the JSON-RPC envelope. Fatal for the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum EnvelopeError {
    /// The body is not a JSON object.
    #[error("body is not an object")]
    NotObject,
    /// `jsonrpc` is not `"2.0"`.
    #[error("jsonrpc is not 2.0")]
    BadJsonrpc,
    /// The id is not an integer from 1 to [`MAX_REQUEST_ID`], or not null.
    #[error("bad id")]
    BadId,
    /// The message has neither `method` nor `id`.
    #[error("neither method nor id")]
    NoMethodOrId,
    /// A response does not hold exactly one of `result` and `error`.
    #[error("not exactly one of result and error")]
    ResultOrError,
}

impl EnvelopeError {
    /// The JSON Pointer of the refused value in `msg`, the message that [`read_envelope`]
    /// refused: the `jsonrpc` or `id` member when the message holds it, else `""`, the
    /// message itself.
    #[must_use]
    pub fn pointer(self, msg: &Value) -> String {
        match self {
            Self::BadJsonrpc => field_place(msg, "jsonrpc"),
            Self::BadId => "/id".to_owned(),
            Self::NotObject | Self::NoMethodOrId | Self::ResultOrError => String::new(),
        }
    }
}

/// What a plugin's message is, once its envelope passed the checks.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Envelope<'a> {
    /// A notification, a request or a response with a null id. v1 has no plugin-to-host
    /// requests, so the host counts these and drops them.
    Unsolicited,
    /// A response that carries a request id.
    Reply {
        /// The request id it answers.
        id: u64,
        /// The `result`, or the `error` object, not yet checked.
        body: ReplyBody<'a>,
    },
}

/// The payload of a response.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum ReplyBody<'a> {
    /// The `result` member.
    Result(&'a Value),
    /// The `error` member.
    Error(&'a Value),
}

/// Check the JSON-RPC envelope of one message a plugin sent, whose out-of-range numbers sit at
/// `overflow`. One in the id breaks the envelope; one in the error object or in the result goes
/// with that member to its reader.
///
/// # Errors
/// The rule the message breaks.
pub fn read_envelope<'a>(
    msg: &'a Value,
    overflow: &Overflow,
) -> Result<Envelope<'a>, EnvelopeError> {
    if !overflow.under("/id").is_empty() {
        return Err(EnvelopeError::BadId);
    }
    let obj = msg.as_object().ok_or(EnvelopeError::NotObject)?;
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(EnvelopeError::BadJsonrpc);
    }
    if obj.contains_key("method") {
        return Ok(Envelope::Unsolicited);
    }
    let id = match obj.get("id") {
        Some(Value::Null) => return Ok(Envelope::Unsolicited),
        Some(v) => v
            .as_u64()
            .filter(|&i| (1..=MAX_REQUEST_ID).contains(&i))
            .ok_or(EnvelopeError::BadId)?,
        None => return Err(EnvelopeError::NoMethodOrId),
    };
    let body = match (obj.get("result"), obj.get("error")) {
        (Some(r), None) => ReplyBody::Result(r),
        (None, Some(e)) => ReplyBody::Error(e),
        _ => return Err(EnvelopeError::ResultOrError),
    };
    Ok(Envelope::Reply { id, body })
}

/// Why a reply, or one entry of it, breaks its shape. The reply or the entry is invalid; the
/// connection stands.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ReplyError {
    /// An error object has no integer `code`.
    #[error("error object without an integer code")]
    ErrorCodeMissing,
    /// An error object has no string `message`.
    #[error("error object without a string message")]
    ErrorMessageMissing,
    /// An error object has no valid `data.slopvac_code`.
    #[error("error object without a valid data.slopvac_code")]
    ErrorPluginCode,
    /// The result has no `results` array.
    #[error("result without a results array")]
    ResultsMissing,
    /// An entry lacks its string id `key`.
    #[error("entry without its {key} id")]
    EntryKeyMissing {
        /// The id field, such as `document`.
        key: String,
    },
    /// An entry answers an id the request did not send.
    #[error("entry for an id the request did not send")]
    ResultNotRequested {
        /// The id the plugin sent.
        id: String,
    },
    /// Two entries answer one id.
    #[error("two entries for one id")]
    ResultDuplicate {
        /// The repeated id.
        id: String,
    },
    /// No entry answers a sent id.
    #[error("no entry for a sent id")]
    ResultMissing {
        /// The sent id.
        id: String,
    },
    /// A reader reads a number that no finite `f64` holds.
    #[error("non-finite number")]
    NonFinite,
    /// A list field of an entry is present and not an array.
    #[error("{field} is not an array")]
    FieldNotArray {
        /// The field, such as `tags`.
        field: String,
    },
    /// A value does not have the shape of its wire type.
    #[error("{what} does not parse")]
    ParseFailed {
        /// What was read, such as `tag`.
        what: String,
        /// The decoder's account. Not an interface.
        error: String,
    },
    /// A tag kind is not kebab-case.
    #[error("tag kind is not kebab-case")]
    TagKind {
        /// The kind the plugin sent.
        kind: String,
    },
    /// A tag span is outside the text or not on valid offsets.
    #[error("tag span outside the text")]
    TagSpan,
    /// A tag confidence is not a number from 0 to 1.
    #[error("tag confidence outside 0 to 1")]
    TagConfidence,
    /// A segment context is not kebab-case.
    #[error("segment context is not kebab-case")]
    SegmentContext,
    /// A segment span is outside the text, not on valid offsets, or before or across the
    /// segment ahead of it.
    #[error("segment span outside the text or out of order")]
    SegmentSpan,
    /// A score is not a number.
    #[error("score is not a number")]
    ScoreNotNumber,
    /// A score is negative.
    #[error("score is negative")]
    ScoreNegative,
    /// A fixer sent more edits than the per-document cap.
    #[error("too many edits")]
    EditsExceed {
        /// The edits sent.
        count: usize,
        /// The cap.
        max: usize,
    },
    /// An edit names a finding the request did not send.
    #[error("edit names an unsent finding")]
    EditMissingFinding {
        /// The index the edit names.
        finding: u64,
    },
    /// An edit span is outside the text or not on valid offsets.
    #[error("edit span outside the text")]
    EditSpan,
    /// An edit lies outside the span of its finding.
    #[error("edit outside its finding")]
    EditOutsideFinding {
        /// The index of the finding.
        index: usize,
    },
    /// Two edits overlap.
    #[error("edits overlap")]
    EditsOverlap,
    /// The edits insert more bytes than the per-document cap.
    #[error("edits insert too many bytes")]
    InsertedExceed {
        /// The bytes inserted.
        inserted: usize,
        /// The cap.
        cap: usize,
    },
    /// A provider entry without `error` lacks `text` or a non-empty `model`.
    #[error("provider entry without text or model")]
    ProviderEntry,
    /// A recipe result has no `files` array.
    #[error("recipe result without a files array")]
    FilesMissing,
    /// A recipe path is not a relative path the host accepts.
    #[error("recipe path refused: {reason}")]
    RecipePath {
        /// The path.
        path: String,
        /// Why it is refused.
        reason: PathError,
    },
    /// A recipe write or merge has no content.
    #[error("recipe write or merge without content")]
    RecipeNoContent {
        /// The path.
        path: String,
    },
    /// Two recipe paths fold to one collision key.
    #[error("recipe path planned twice")]
    RecipePathTwice {
        /// The later path.
        path: String,
    },
    /// A refusal of the value at `pointer`, a JSON Pointer (RFC 6901) into the checked value.
    #[error("{error}")]
    At {
        /// Where: the field of the wrong type, or the object that lacks a field, as a JSON
        /// Schema validator reports the instance location.
        pointer: String,
        /// The refusal there.
        error: Box<ReplyError>,
    },
}

impl ReplyError {
    /// The JSON Pointer of the refused value, relative to the value the check read; `""` for
    /// that value itself.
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

    pub(crate) fn at(self, pointer: impl Into<String>) -> Self {
        let pointer = pointer.into();
        if pointer.is_empty() {
            return self;
        }
        Self::At {
            pointer,
            error: Box::new(self),
        }
    }

    /// The refusal with `prefix` ahead of its place, for a check that read a part of a value.
    pub(crate) fn under(self, prefix: &str) -> Self {
        match self {
            Self::At { pointer, error } => Self::At {
                pointer: format!("{prefix}{pointer}"),
                error,
            },
            other => other.at(prefix),
        }
    }

    /// The output rule this error breaks, which the driver names on standard error.
    #[must_use]
    pub fn rule(&self) -> OutputRule {
        match self.unplaced() {
            Self::TagKind { .. } => OutputRule::TagKind,
            Self::TagSpan => OutputRule::TagSpan,
            Self::TagConfidence => OutputRule::TagConfidence,
            Self::SegmentContext => OutputRule::SegmentContext,
            Self::SegmentSpan => OutputRule::SegmentSpan,
            Self::ScoreNotNumber => OutputRule::ScoreNotNumber,
            Self::ScoreNegative => OutputRule::ScoreNegative,
            Self::EditsExceed { .. } => OutputRule::EditsExceed,
            Self::EditMissingFinding { .. } => OutputRule::EditMissingFinding,
            Self::EditSpan => OutputRule::EditSpan,
            Self::EditOutsideFinding { .. } => OutputRule::EditOutsideFinding,
            Self::EditsOverlap => OutputRule::EditsOverlap,
            Self::InsertedExceed { .. } => OutputRule::InsertedExceed,
            Self::ProviderEntry => OutputRule::ProviderEntry,
            Self::RecipePath { .. } => OutputRule::RecipePath,
            Self::RecipeNoContent { .. } => OutputRule::RecipeNoContent,
            Self::RecipePathTwice { .. } => OutputRule::RecipePathTwice,
            _ => OutputRule::Other,
        }
    }
}

/// The place of a field that a check found missing or of the wrong type: the field itself when
/// `v` holds it, else `v`, the object that lacks it.
fn field_place(v: &Value, field: &str) -> String {
    if v.get(field).is_some() {
        format!("/{}", field.replace('~', "~0").replace('/', "~1"))
    } else {
        String::new()
    }
}

/// A JSON-RPC error object as a plugin sent it, its shape checked.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct WireError {
    /// The numeric JSON-RPC code.
    pub code: i64,
    /// The message text. Not an interface.
    pub message: String,
    /// The kebab-case `data.slopvac_code`. Untrusted detail: the numeric code decides what a
    /// reader reports.
    pub slopvac_code: String,
    /// The `data` object, or null.
    pub data: Value,
}

/// Read a JSON-RPC error object, the error of a response or of one batch entry.
///
/// # Errors
/// The [`ReplyError`] for a missing or mistyped field.
pub fn parse_error_object(v: &Value) -> Result<WireError, ReplyError> {
    let code = v
        .get("code")
        .and_then(Value::as_i64)
        .ok_or_else(|| ReplyError::ErrorCodeMissing.at(field_place(v, "code")))?;
    let message = v
        .get("message")
        .and_then(Value::as_str)
        .ok_or_else(|| ReplyError::ErrorMessageMissing.at(field_place(v, "message")))?;
    let slopvac_code = v
        .pointer("/data/slopvac_code")
        .and_then(Value::as_str)
        .filter(|s| is_slopvac_code(s))
        .ok_or_else(|| {
            let place = match v.get("data") {
                Some(data) => format!("/data{}", field_place(data, "slopvac_code")),
                None => String::new(),
            };
            ReplyError::ErrorPluginCode.at(place)
        })?;
    Ok(WireError {
        code,
        message: message.to_owned(),
        slopvac_code: slopvac_code.to_owned(),
        data: v.get("data").cloned().unwrap_or(Value::Null),
    })
}

/// Whether `s` matches `^[a-z][a-z0-9-]*$`.
#[must_use]
pub fn is_kebab(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Whether `s` is a `slopvac_code`: kebab-case words of lowercase letters and digits, the first
/// starting with a letter.
pub(crate) fn is_slopvac_code(s: &str) -> bool {
    let mut parts = s.split('-');
    parts.next().is_some_and(|p| {
        p.starts_with(|c: char| c.is_ascii_lowercase())
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    }) && parts.all(|p| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

/// Match the `results` entries of `result` to the sent ids, by the id field `key`.
///
/// Returns the entries in sent order. A missing, extra or duplicate entry invalidates the whole
/// result (plugin-protocol.md section 5.3).
///
/// # Errors
/// The [`ReplyError`] of the first mismatch.
pub fn match_entries<'a>(
    result: &'a Value,
    key: &str,
    sent: &[&str],
) -> Result<Vec<&'a Value>, ReplyError> {
    let entries = result
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| ReplyError::ResultsMissing.at(field_place(result, "results")))?;
    let mut by_id: HashMap<&str, &Value> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        let id = e.get(key).and_then(Value::as_str).ok_or_else(|| {
            ReplyError::EntryKeyMissing {
                key: key.to_owned(),
            }
            .at(format!("/results/{i}{}", field_place(e, key)))
        })?;
        let place = || format!("/results/{i}{}", field_place(e, key));
        if !sent.contains(&id) {
            return Err(ReplyError::ResultNotRequested { id: id.to_owned() }.at(place()));
        }
        if by_id.insert(id, e).is_some() {
            return Err(ReplyError::ResultDuplicate { id: id.to_owned() }.at(place()));
        }
    }
    sent.iter()
        .map(|id| {
            by_id.get(id).copied().ok_or_else(|| {
                ReplyError::ResultMissing {
                    id: (*id).to_owned(),
                }
                .at("/results")
            })
        })
        .collect()
}

/// Run `read` on `v`, unless it reads a place in `overflow`, the out-of-range numbers at or
/// below `v`: such a value is invalid as [`ReplyError::NonFinite`] (plugin-protocol.md section
/// 2.2). A place that `read` ignores, such as an extension field, leaves the value valid.
///
/// # Errors
/// [`ReplyError::NonFinite`], placed at the number, for a non-finite number that `read` reads,
/// and whatever `read` returns.
pub fn checked<T, E: From<ReplyError> + std::fmt::Debug>(
    v: &Value,
    overflow: &Overflow,
    read: impl Fn(&Value) -> Result<T, E>,
) -> Result<T, E> {
    if let Some(place) = overflow.first_read_by(v, &read) {
        return Err(ReplyError::NonFinite.at(place).into());
    }
    read(v)
}

/// A half-open byte range into a document's text.
///
/// Fields sit in alphabetical order, the order of the wire bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    /// One past the last byte.
    pub end: u64,
    /// First byte.
    pub start: u64,
}

/// Whether `offset` is a valid position in `text` (positions.md, "Valid offsets"): on a code
/// point boundary, outside a leading BOM and not between the CR and LF of one CRLF.
fn offset_is_valid(text: &str, offset: usize) -> bool {
    let bytes = text.as_bytes();
    let inside_bom = text.starts_with('\u{feff}') && (1..3).contains(&offset);
    let inside_crlf =
        offset > 0 && bytes.get(offset - 1) == Some(&b'\r') && bytes.get(offset) == Some(&b'\n');
    text.is_char_boundary(offset) && !inside_bom && !inside_crlf
}

impl Span {
    /// The range from `start` to `end`.
    #[must_use]
    pub const fn new(start: u64, end: u64) -> Self {
        Self { end, start }
    }

    /// Whether the span lies inside `text` on valid offsets: character boundaries, outside a
    /// leading BOM, not between the CR and LF of a CRLF.
    #[must_use]
    pub fn fits(&self, text: &str) -> bool {
        let (Ok(s), Ok(e)) = (usize::try_from(self.start), usize::try_from(self.end)) else {
            return false;
        };
        s <= e && e <= text.len() && offset_is_valid(text, s) && offset_is_valid(text, e)
    }

    /// Whether `inner` lies inside `self`, endpoints included.
    #[must_use]
    pub fn contains(&self, inner: &Span) -> bool {
        self.start <= inner.start && inner.end <= self.end && inner.start <= inner.end
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[rstest::rstest]
    #[case(json!([]), EnvelopeError::NotObject)]
    #[case(json!({"jsonrpc": "1.0", "id": 1, "result": 1}), EnvelopeError::BadJsonrpc)]
    #[case(json!({"jsonrpc": "2.0", "id": 0, "result": 1}), EnvelopeError::BadId)]
    #[case(json!({"jsonrpc": "2.0", "id": 9_007_199_254_740_992_u64, "result": 1}), EnvelopeError::BadId)]
    #[case(json!({"jsonrpc": "2.0", "result": 1}), EnvelopeError::NoMethodOrId)]
    #[case(json!({"jsonrpc": "2.0", "id": 1}), EnvelopeError::ResultOrError)]
    #[case(json!({"jsonrpc": "2.0", "id": 1, "result": 1, "error": {}}), EnvelopeError::ResultOrError)]
    fn a_broken_envelope_names_its_rule(#[case] msg: Value, #[case] want: EnvelopeError) {
        assert_eq!(read_envelope(&msg, &Overflow::default()), Err(want));
    }

    #[rstest::rstest]
    #[case::no_jsonrpc(json!({"id": 1, "result": 1}), "")]
    #[case::wrong_jsonrpc(json!({"jsonrpc": "1.0", "id": 1, "result": 1}), "/jsonrpc")]
    #[case::bad_id(json!({"jsonrpc": "2.0", "id": 0, "result": 1}), "/id")]
    #[case::both(json!({"jsonrpc": "2.0", "id": 1}), "")]
    fn a_broken_envelope_names_its_place(#[case] msg: Value, #[case] pointer: &str) {
        let err = read_envelope(&msg, &Overflow::default()).unwrap_err();
        assert_eq!(err.pointer(&msg), pointer);
    }

    #[test]
    fn a_reply_and_an_unsolicited_message_are_told_apart() {
        let reply = json!({"jsonrpc": "2.0", "id": 3, "result": {"a": 1}});
        assert_eq!(
            read_envelope(&reply, &Overflow::default()),
            Ok(Envelope::Reply {
                id: 3,
                body: ReplyBody::Result(&json!({"a": 1}))
            })
        );
        for msg in [
            json!({"jsonrpc": "2.0", "method": "x"}),
            json!({"jsonrpc": "2.0", "id": null, "error": {}}),
        ] {
            assert_eq!(
                read_envelope(&msg, &Overflow::default()),
                Ok(Envelope::Unsolicited)
            );
        }
    }

    #[test]
    fn an_error_object_needs_code_message_and_a_kebab_slopvac_code() {
        let ok =
            json!({"code": -32005, "message": "m", "data": {"slopvac_code": "request-cancelled"}});
        assert_eq!(parse_error_object(&ok).map(|e| e.code), Ok(-32005));
        for (v, want) in [
            (json!({"message": "m"}), ReplyError::ErrorCodeMissing),
            (json!({"code": 1}), ReplyError::ErrorMessageMissing),
            (
                json!({"code": 1, "message": "m"}),
                ReplyError::ErrorPluginCode,
            ),
            (
                json!({"code": 1, "message": "m", "data": {"slopvac_code": "Bad--code"}}),
                ReplyError::ErrorPluginCode,
            ),
        ] {
            assert_eq!(
                parse_error_object(&v).map_err(|e| e.unplaced().clone()),
                Err(want),
                "{v}"
            );
        }
    }

    #[test]
    fn entries_match_sent_ids_in_sent_order() {
        let r = json!({"results": [{"document": "b"}, {"document": "a"}]});
        let got = match_entries(&r, "document", &["a", "b"]).unwrap();
        assert_eq!(got, [&json!({"document": "a"}), &json!({"document": "b"})]);
        let dup = json!({"results": [{"document": "a"}, {"document": "a"}]});
        assert_eq!(
            match_entries(&dup, "document", &["a"]).map_err(|e| e.unplaced().clone()),
            Err(ReplyError::ResultDuplicate { id: "a".into() })
        );
        assert_eq!(
            match_entries(&json!({"results": []}), "document", &["a"])
                .map_err(|e| e.unplaced().clone()),
            Err(ReplyError::ResultMissing { id: "a".into() })
        );
    }

    /// An error object's refusal names the field of the wrong type, or the object that lacks
    /// it.
    #[rstest::rstest]
    #[case::code_missing(json!({"message": "m"}), "")]
    #[case::code_string(json!({"code": "1", "message": "m"}), "/code")]
    #[case::message_wrong(json!({"code": 1, "message": 2}), "/message")]
    #[case::no_data(json!({"code": 1, "message": "m"}), "")]
    #[case::no_code_in_data(json!({"code": 1, "message": "m", "data": {}}), "/data")]
    #[case::bad_code(json!({"code": 1, "message": "m", "data": {"slopvac_code": "X"}}), "/data/slopvac_code")]
    fn an_error_object_refusal_names_its_place(#[case] v: Value, #[case] pointer: &str) {
        assert_eq!(parse_error_object(&v).unwrap_err().pointer(), pointer);
    }

    /// A batch refusal names the entry, or its id field when the entry holds one.
    #[rstest::rstest]
    #[case::no_results(json!({}), "")]
    #[case::results_not_array(json!({"results": {}}), "/results")]
    #[case::no_id(json!({"results": [{"document": "a"}, {}]}), "/results/1")]
    #[case::id_not_string(json!({"results": [{"document": 1}]}), "/results/0/document")]
    #[case::not_sent(json!({"results": [{"document": "a"}, {"document": "z"}]}), "/results/1/document")]
    #[case::repeated(json!({"results": [{"document": "a"}, {"document": "a"}]}), "/results/1/document")]
    #[case::missing(json!({"results": []}), "/results")]
    fn a_batch_refusal_names_its_place(#[case] v: Value, #[case] pointer: &str) {
        assert_eq!(
            match_entries(&v, "document", &["a"]).unwrap_err().pointer(),
            pointer
        );
    }

    #[test]
    fn spans_must_sit_on_valid_offsets() {
        let span = |start, end| Span { end, start };
        assert!(span(0, 3).fits("abc"));
        assert!(!span(0, 4).fits("abc"));
        assert!(!span(2, 1).fits("abc"));
        assert!(!span(1, 1).fits("\r\n"));
        assert!(!span(0, 1).fits("é"));
        assert!(!span(1, 3).fits("\u{feff}a"));
    }
}
