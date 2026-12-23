//! The `binary-extractor/extract` hook: the wire adapter of plugin-protocol.md section 5.5.
//!
//! [`Plugin::binary_extract`] sends one file to a plugin's binary extractor and returns the
//! answer as the [`Reply`] that the engine's native adapter returns too. The host checks the
//! request before it encodes the file (section 5.5.6), maps the four per-document error codes
//! of section 5.5.4 to a [`Failure`], and passes the answer through the shared validator of
//! `slopvac-extract` as [`Extractor::Plugin`]. A transport failure stays a [`PluginError`]:
//! the caller records it as the document's `unchecked` entry.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::Value;
use slopvac_extract::{
    BinaryFormat, BudgetName, ByteSpan, DeclineReason, Extraction, Extractor, Failure, FieldFault,
    InvalidReason, ReadOutcome, Reply, Segment, Unsupported, ValidationError, validate,
};

use crate::error::{PluginError, Refusal, RpcError};
use crate::error_codes::{
    BINARY_ENCRYPTED, BINARY_INPUT_DECLINED, EXTRACT_BUDGET, EXTRACT_MALFORMED, EXTRACT_UNSUPPORTED,
};
use crate::hooks::{self, from, match_entries, parse_error_object};
use crate::host::{Outgoing, Plugin};
use crate::messages::host::{HostPhrase, HostText};
use crate::protocol::{
    BinaryDocument, BinaryExtractParams, HookKind, Request, encode_capped, request_len_as,
};

/// The id of the one document of each request.
pub(crate) const DOCUMENT_ID: &str = "d1";

/// The keys of a result entry for a document the extractor read.
const READ_KEYS: [&str; 3] = ["outcome", "segments", "unsupported"];

/// The sizes of one request, worked out from the file length before any byte is encoded
/// (section 5.5.6, steps 1 and 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Preflight {
    /// The base64 length of the file: 4 × ⌈n / 3⌉.
    base64: u64,
    /// The envelope plus the base64 length.
    request: u64,
    /// The raw bytes, the base64 text and the request, held against the in-flight budget.
    reservation: u64,
}

impl Preflight {
    /// The sizes for a file of `length` bytes in a request whose envelope, the same request
    /// with an empty `bytes`, has `envelope` bytes. `None` when the arithmetic overflows,
    /// which no admissible request does.
    fn new(length: u64, envelope: u64) -> Option<Self> {
        let base64 = length.div_ceil(3).checked_mul(4)?;
        let request = envelope.checked_add(base64)?;
        let reservation = length.checked_add(base64)?.checked_add(request)?;
        Some(Self {
            base64,
            request,
            reservation,
        })
    }
}

/// `n` as a `u64`. The conversion is lossless: `usize` has at most 64 bits on every target.
fn wide(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// A segment as the wire carries it (`BinarySegment`).
///
/// The `Wire*` types are written by hand, not generated from the schema. The schema is generated
/// from Rust (`slopvac-schemas` reads the schema-only twins in `protocol/schema.rs`), so no
/// generated Rust type exists to use. They only decode: the rules beyond the shape, such as span
/// bounds and the caps, belong to the shared validator of `slopvac-extract`, which the native
/// adapter runs too.
#[derive(Deserialize)]
struct WireSegment {
    part: String,
    locator: String,
    span: WireSpan,
    text: String,
    context: String,
    role: String,
    /// A present key holds a string; the shared validator checks the value.
    #[serde(default, deserialize_with = "present_string")]
    kind: Option<String>,
}

/// A byte range as the wire carries it (`BinarySpan`).
#[derive(Deserialize)]
struct WireSpan {
    start: u64,
    end: u64,
}

/// Skipped content as the wire carries it (`BinaryUnsupported`). `locator` and `media_type` may
/// be left out, but a present key must hold a string: `null` is malformed output.
#[derive(Deserialize)]
struct WireUnsupported {
    part: String,
    #[serde(default, deserialize_with = "present_string")]
    locator: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    media_type: Option<String>,
}

/// A key that is present holds a string. Only a missing key, through `#[serde(default)]`,
/// gives `None`.
fn present_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

/// The outcome of a document the extractor read.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum WireOutcome {
    Extracted,
    Empty,
    NoSource,
}

/// A result entry for a document the extractor read.
#[derive(Deserialize)]
struct WireRead {
    outcome: WireOutcome,
    #[serde(default)]
    segments: Vec<WireSegment>,
    #[serde(default, deserialize_with = "present_nonempty")]
    unsupported: Vec<WireUnsupported>,
}

/// A present `unsupported` key holds at least one entry (`minItems: 1` in the published
/// `BinaryExtractResult`). Only a missing key, through `#[serde(default)]`, gives an empty list.
fn present_nonempty<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<WireUnsupported>, D::Error> {
    let entries = Vec::<WireUnsupported>::deserialize(d)?;
    if entries.is_empty() {
        return Err(serde::de::Error::invalid_length(0, &"at least one entry"));
    }
    Ok(entries)
}

impl From<WireRead> for Extraction {
    fn from(read: WireRead) -> Self {
        let outcome = match read.outcome {
            WireOutcome::Extracted => ReadOutcome::Extracted,
            WireOutcome::Empty => ReadOutcome::Empty,
            WireOutcome::NoSource => ReadOutcome::NoSource,
        };
        let segments = read
            .segments
            .into_iter()
            .map(|s| {
                let span = ByteSpan::new(s.span.start, s.span.end);
                let segment = Segment::new(s.part, s.locator, span, s.text, s.context, s.role);
                match s.kind {
                    Some(kind) => segment.with_kind(kind),
                    None => segment,
                }
            })
            .collect();
        let unsupported = read
            .unsupported
            .into_iter()
            .map(|u| {
                let entry = Unsupported::new(u.part);
                let entry = match u.locator {
                    Some(l) => entry.with_locator(l),
                    None => entry,
                };
                match u.media_type {
                    Some(m) => entry.with_media_type(m),
                    None => entry,
                }
            })
            .collect();
        Self::new(outcome, segments, unsupported)
    }
}

/// The failure that a per-document error stands for, or `None` for a code outside the four
/// of section 5.5.4.
///
/// # Errors
/// [`PluginError::OutputInvalid`] when the error lacks the data its code requires: a decline
/// reason in the closed list, or a budget name and limit.
fn failure_of(error: &RpcError) -> Option<Result<Failure, PluginError>> {
    let data = |key: &str| error.data.get(key);
    // The place of a missing or mistyped `data` member: the member when `data` holds it, else
    // `data`, the object that lacks it.
    let place = |key: &str| match data(key) {
        Some(_) => format!("/error/data/{key}"),
        None => "/error/data".to_owned(),
    };
    let failure = match error.code_name() {
        BINARY_INPUT_DECLINED => data("reason")
            .and_then(Value::as_str)
            .and_then(DeclineReason::from_wire)
            .map(Failure::Declined)
            .ok_or_else(|| {
                output_invalid(&ValidationError::invalid(
                    Extractor::Plugin,
                    InvalidReason::DeclineReason,
                ))
                .under(&place("reason"))
            }),
        EXTRACT_MALFORMED => Ok(Failure::Malformed),
        BINARY_ENCRYPTED => Ok(Failure::Encrypted),
        EXTRACT_BUDGET => data("budget")
            .and_then(Value::as_str)
            .zip(data("limit").and_then(Value::as_u64))
            .map(|(budget, limit)| Failure::Budget {
                budget: BudgetName::parse(budget),
                limit,
            })
            .ok_or_else(|| {
                let field = if data("budget").and_then(Value::as_str).is_none() {
                    "budget"
                } else {
                    "limit"
                };
                PluginError::OutputInvalid(
                    Refusal::new(
                        HostText::BinaryErrorData {
                            code: EXTRACT_BUDGET.to_owned(),
                        }
                        .to_string(),
                    )
                    .at(place(field)),
                )
            }),
        _ => return None,
    };
    Some(failure)
}

fn output_invalid(error: &ValidationError) -> PluginError {
    PluginError::OutputInvalid(Refusal::new(error.to_string()))
}

/// The member of a segment or skipped-content entry that `fault` names.
fn fault_field(fault: FieldFault) -> &'static str {
    match fault {
        FieldFault::PartEmpty | FieldFault::PartCharacter => "/part",
        FieldFault::LocatorEmpty | FieldFault::LocatorCharacter => "/locator",
        FieldFault::SpanReversed | FieldFault::SpanBeyondFile => "/span",
        FieldFault::TextEmpty => "/text",
        FieldFault::Context => "/context",
        FieldFault::Role | FieldFault::RoleLength => "/role",
        FieldFault::Kind => "/kind",
        FieldFault::MediaTypeEmpty | FieldFault::MediaTypeLength => "/media_type",
        _ => "",
    }
}

/// The place in `entry`, the wire result entry, of the value that the validator refused for
/// `reason`. An ordinal is 1-based; a list the entry lacks is the entry itself.
fn invalid_place(entry: &Value, reason: &InvalidReason) -> String {
    let item = |list: &str, ordinal: usize, field: &str| {
        format!("/{list}/{}{field}", ordinal.saturating_sub(1))
    };
    match reason {
        InvalidReason::NoSegments if entry.get("segments").is_none() => String::new(),
        InvalidReason::NoSegments | InvalidReason::SegmentsNotAllowed(_) => "/segments".into(),
        InvalidReason::UnsupportedNotAllowed => "/unsupported".into(),
        InvalidReason::Segment { ordinal, fault } => {
            item("segments", *ordinal, fault_field(*fault))
        }
        InvalidReason::Unsupported { ordinal, fault } => {
            item("unsupported", *ordinal, fault_field(*fault))
        }
        InvalidReason::DuplicateSegment { ordinal, .. }
        | InvalidReason::DuplicateLocator { ordinal, .. } => item("segments", *ordinal, "/locator"),
        InvalidReason::BudgetLimit { .. } => "/error/data/limit".into(),
        InvalidReason::DeclineReason => "/error/data/reason".into(),
        _ => String::new(),
    }
}

/// The reply that one result entry holds, before validation.
///
/// # Errors
/// [`PluginError::OutputInvalid`] for an entry that breaks the result shape, and the
/// plugin's [`PluginError::Rpc`] for a per-document error outside section 5.5.4, such as
/// `message-too-large` for a reply that would not fit.
pub(crate) fn decode_entry(entry: &Value) -> Result<Reply, PluginError> {
    let Some(error) = entry.get("error") else {
        return from::<WireRead>(entry, "binary result").map(|r| Reply::Read(r.into()));
    };
    if READ_KEYS.iter().any(|k| entry.get(k).is_some()) {
        return Err(PluginError::OutputInvalid(Refusal::new(
            HostPhrase::BinaryEntryMixed.as_static(),
        )));
    }
    let error = parse_error_object(error).map_err(|e| e.under("/error"))?;
    // Section 5.5.4: `extract-unsupported` is a host notice, never a per-document error. The
    // label is refused before the number is mapped, whatever the number is.
    if error.plugin_code == EXTRACT_UNSUPPORTED {
        return Err(PluginError::OutputInvalid(
            Refusal::new(HostPhrase::BinaryErrorNotice.as_static()).at("/error/data/slopvac_code"),
        ));
    }
    match failure_of(&error) {
        Some(failure) => failure.map(Reply::Failed),
        None => Err(PluginError::Rpc(error)),
    }
}

/// Pass `reply`, decoded from the result entry `entry`, through the shared validator. A
/// breached budget, the locator cap included, fails the document with `extract-budget`
/// (section 5.5.5). Any other broken rule is `plugin-output-invalid` at its place in `entry`.
pub(crate) fn checked(entry: &Value, byte_length: u64, reply: Reply) -> Result<Reply, PluginError> {
    match validate(byte_length, reply.clone(), Extractor::Plugin) {
        Ok(_) => Ok(reply),
        Err(ValidationError::Budget { budget, limit }) => {
            Ok(Reply::Failed(Failure::Budget { budget, limit }))
        }
        Err(e) => {
            let place = match &e {
                ValidationError::Invalid { reason, .. } => invalid_place(entry, reason),
                _ => String::new(),
            };
            Err(output_invalid(&e).under(&place))
        }
    }
}

impl Plugin {
    /// Read one binary file of `format` through the `binary-extractor` hook `hook`.
    ///
    /// `path` is the document path; the plugin sees it only when `document-path` was granted
    /// (section 8.1). The request carries the whole file as base64 (section 5.5.2). Before
    /// anything is encoded, the host checks the request size against the negotiated
    /// `maxMessageBytes` and the reservation against the in-flight budget (section 5.5.6).
    /// The answer passes the shared validator, so a returned [`Reply`] is valid for a file of
    /// `bytes.len()` bytes: a breached budget, such as a locator over 1024 characters as sent
    /// or 3072 once escaped, comes back as [`Failure::Budget`].
    ///
    /// # Errors
    /// Every failure that leaves the document without an extractor answer, each under its own
    /// code: `message-too-large` for a request that does not fit, `plugin-timeout` for the
    /// hook timer of section 6.3, `plugin-output-invalid` for an answer the validator or the
    /// result shape refuses, `plugin-usage` for a hook that was not offered or a format it
    /// does not declare, and the codes of the transport and the process.
    pub fn binary_extract(
        &self,
        hook: &str,
        format: BinaryFormat,
        bytes: &[u8],
        path: Option<&str>,
    ) -> Result<Reply, PluginError> {
        let kind = HookKind::BinaryExtractor;
        self.check_format(hook, format)?;
        self.require_offered(kind, hook)?;
        let negotiated = self.negotiated();
        let path = path.filter(|_| negotiated.document_path);
        let length = wide(bytes.len());
        let document = |encoded| BinaryDocument {
            byte_length: length,
            bytes: encoded,
            format: format.as_str(),
            id: DOCUMENT_ID,
            path,
        };
        // The id comes first, so the envelope counts the digits that the frame carries.
        let id = self.request_id()?;
        let method = kind.method();
        let envelope = request_len_as(
            id,
            method,
            &BinaryExtractParams {
                documents: &[document("")],
                extractor: hook,
            },
        )?;
        let limit = negotiated.max_message_bytes;
        let max = wide(limit);
        let sizes = Preflight::new(length, wide(envelope));
        let Some(sizes) = sizes.filter(|s| s.request <= max) else {
            return Err(PluginError::MessageTooLarge(
                HostText::BinaryTooLarge {
                    length,
                    needed: sizes.map_or(u64::MAX, |s| s.request),
                    max,
                }
                .to_string(),
            ));
        };
        // Admission waits until the reservation fits (section 5.5.6, step 2); the hook timer of
        // section 6.3 starts once the request is admitted.
        let Ok(held) = self.binary_budget.reserve(sizes.reservation) else {
            return Ok(Reply::Failed(Failure::Budget {
                budget: BudgetName::InFlight,
                limit: self.binary_budget.capacity(),
            }));
        };
        let deadline = self.hook_deadline(kind);
        #[cfg(any(test, feature = "test-support"))]
        if let Some(seam) = &self.binary_reserved_hook {
            seam.call();
        }
        // Both sizes are at most the negotiated limit, so they fit a `usize`.
        let base64 = usize::try_from(sizes.base64).unwrap_or(limit);
        let mut encoded = String::with_capacity(base64);
        STANDARD.encode_string(bytes, &mut encoded);
        let params = BinaryExtractParams {
            documents: &[document(&encoded)],
            extractor: hook,
        };
        let request = usize::try_from(sizes.request).unwrap_or(limit);
        let body = encode_capped(&Request::new(id, method, Some(&params)), limit, request)?;
        drop(encoded);
        let frame = Outgoing::held(body, held);
        let result = self.call_frame(kind, hook, id, frame, deadline)?;
        let entries = match_entries(&result.value, "document", &[DOCUMENT_ID])?;
        let Some(entry) = entries.first() else {
            return unreachable_entry();
        };
        // One document, so its entry is the only one in `results`.
        let overflow = result.overflow.under("/results/0");
        hooks::checked(entry, &overflow, decode_entry)
            .and_then(|reply| checked(entry, length, reply))
            .map_err(|e| e.under("/results/0"))
    }

    /// Refuse a format that the offered hook does not list (section 5.5.1). A hook that was not
    /// offered is left to the call, which refuses it with its own message.
    fn check_format(&self, hook: &str, format: BinaryFormat) -> Result<(), PluginError> {
        let kind = HookKind::BinaryExtractor.as_str();
        let offered = self
            .negotiated()
            .hooks
            .iter()
            .find(|h| h.kind == kind && h.id == hook);
        match offered {
            Some(h) if !h.formats.iter().any(|f| f == format.as_str()) => Err(PluginError::Usage(
                HostText::FormatNotDeclared {
                    name: self.name().to_owned(),
                    id: hook.to_owned(),
                    format: format.as_str().to_owned(),
                }
                .to_string(),
            )),
            _ => Ok(()),
        }
    }
}

/// `match_entries` returns one entry per sent id, so a request with one document has one.
pub(crate) fn unreachable_entry() -> Result<Reply, PluginError> {
    Err(PluginError::OutputInvalid(
        Refusal::new(
            HostText::ResultMissing {
                id: DOCUMENT_ID.to_owned(),
            }
            .to_string(),
        )
        .at("/results"),
    ))
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::expect_used,
        clippy::unwrap_used,
        clippy::panic,
        reason = "test code: a panic is a failed test"
    )]

    use rstest::rstest;
    use serde_json::json;
    use slopvac_extract::{Disposition, MAX_ESCAPED_LOCATOR_CHARS, MAX_IN_FLIGHT_BYTES};

    use super::*;
    use crate::protocol::RequestId;

    /// The message as serialized, with no limit.
    fn encode<T: serde::Serialize>(msg: &T) -> Result<Vec<u8>, PluginError> {
        encode_capped(msg, usize::MAX, 0)
    }

    const FRAMES: &str =
        include_str!("../../../schemas/v3/conformance/plugin-protocol/binary-frames.json");
    const LOCATORS: &str =
        include_str!("../../../schemas/v3/conformance/plugin-protocol/binary-locator-escape.json");

    fn frames() -> Value {
        serde_json::from_str(FRAMES).unwrap()
    }

    fn rows<'a>(file: &'a Value, key: &str) -> &'a [Value] {
        file[key].as_array().unwrap()
    }

    fn template_extractor(file: &Value) -> String {
        file["request"]["params"]["extractor"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The id of the vector template's request.
    fn template_id(file: &Value) -> RequestId {
        RequestId::new(file["request"]["id"].as_u64().unwrap()).unwrap()
    }

    /// The envelope of the vector template for `case`: the request with an empty `bytes`.
    fn envelope(file: &Value, case: &Value) -> u64 {
        let extractor = template_extractor(file);
        let document = BinaryDocument {
            byte_length: case["byte_length"].as_u64().unwrap(),
            bytes: "",
            format: "docx",
            id: case["document_id"].as_str().unwrap(),
            path: None,
        };
        let params = BinaryExtractParams {
            documents: &[document],
            extractor: &extractor,
        };
        let method = HookKind::BinaryExtractor.method();
        wide(request_len_as(template_id(file), method, &params).unwrap())
    }

    #[test]
    fn the_base64_lengths_follow_the_vectors() {
        for row in rows(&frames(), "base64_lengths") {
            let n = row["bytes"].as_u64().unwrap();
            let sizes = Preflight::new(n, 0).unwrap();
            assert_eq!(sizes.base64, row["length"].as_u64().unwrap(), "{row}");
            let real = STANDARD.encode(vec![0_u8; usize::try_from(n).unwrap()]);
            assert_eq!(wide(real.len()), sizes.base64, "{row}");
        }
    }

    #[test]
    fn the_preflight_admits_and_refuses_the_vector_rows() {
        let file = frames();
        for case in rows(&file, "preflight") {
            let id = &case["id"];
            let n = case["byte_length"].as_u64().unwrap();
            let envelope = envelope(&file, case);
            assert_eq!(envelope, case["envelope_bytes"].as_u64().unwrap(), "{id}");
            let sizes = Preflight::new(n, envelope).unwrap();
            assert_eq!(
                sizes.base64,
                case["base64_length"].as_u64().unwrap(),
                "{id}"
            );
            assert_eq!(
                sizes.request,
                case["preflight_bytes"].as_u64().unwrap(),
                "{id}"
            );
            let admissible = sizes.request <= case["max_message_bytes"].as_u64().unwrap();
            assert_eq!(admissible, case["admissible"].as_bool().unwrap(), "{id}");
            if admissible {
                let held = case["reservation_bytes"].as_u64().unwrap();
                assert_eq!(sizes.reservation, held, "{id}");
            }
        }
    }

    #[test]
    fn the_final_gate_measures_the_vector_frames_as_serialized() {
        let file = frames();
        let extractor = template_extractor(&file);
        for case in rows(&file, "frames") {
            let id = &case["id"];
            let n = usize::try_from(case["byte_length"].as_u64().unwrap()).unwrap();
            let encoded = STANDARD.encode(vec![0_u8; n]);
            let document = BinaryDocument {
                byte_length: wide(n),
                bytes: &encoded,
                format: "docx",
                id: case["document_id"].as_str().unwrap(),
                path: None,
            };
            let params = BinaryExtractParams {
                documents: &[document],
                extractor: &extractor,
            };
            let request = Request::new(
                template_id(&file),
                HookKind::BinaryExtractor.method(),
                Some(&params),
            );
            let size = wide(encode(&request).unwrap().len());
            assert_eq!(size, case["request_bytes"].as_u64().unwrap(), "{id}");
            let admissible = size <= case["max_message_bytes"].as_u64().unwrap();
            assert_eq!(admissible, case["admissible"].as_bool().unwrap(), "{id}");
            let sizes = Preflight::new(wide(n), envelope(&file, case)).unwrap();
            assert_eq!(sizes.request, size, "{id}: the preflight equals the frame");
        }
    }

    #[rstest]
    #[case::one_digit(9)]
    #[case::two_digits(10)]
    #[case::two_digits_at_most(99)]
    #[case::three_digits(100)]
    fn the_preflight_equals_the_frame_at_every_id_width(#[case] id: u64) {
        let id = RequestId::new(id).unwrap();
        let method = HookKind::BinaryExtractor.method();
        let n = 49_026_usize;
        let document = |bytes| BinaryDocument {
            byte_length: wide(n),
            bytes,
            format: "docx",
            id: DOCUMENT_ID,
            path: Some("docs/a \"b\".docx"),
        };
        let envelope = request_len_as(
            id,
            method,
            &BinaryExtractParams {
                documents: &[document("")],
                extractor: "office123",
            },
        )
        .unwrap();
        let sizes = Preflight::new(wide(n), wide(envelope)).unwrap();
        let encoded = STANDARD.encode(vec![0_u8; n]);
        let params = BinaryExtractParams {
            documents: &[document(&encoded)],
            extractor: "office123",
        };
        let frame = encode(&Request::new(id, method, Some(&params))).unwrap();
        assert_eq!(sizes.request, wide(frame.len()));
    }

    #[test]
    fn the_capped_serializer_stops_at_the_limit_and_reports_the_exact_size() {
        let method = HookKind::BinaryExtractor.method();
        let text = "x".repeat(100);
        let request = Request::new(RequestId::new(10).unwrap(), method, Some(&text));
        let size = encode(&request).unwrap().len();
        assert_eq!(encode_capped(&request, size, 0).unwrap().len(), size);
        let error = encode_capped(&request, size - 1, 0).unwrap_err();
        assert_eq!(error.slopvac_code(), "message-too-large");
        let shown = error.to_string();
        let want = format!("{size} bytes exceed the limit of {}", size - 1);
        assert!(shown.contains(&want), "{shown}");
    }

    #[test]
    fn a_reservation_over_the_in_flight_budget_is_refused_in_the_vector_rows() {
        let file = frames();
        assert_eq!(file["in_flight_budget_bytes"], json!(MAX_IN_FLIGHT_BYTES));
        for case in rows(&file, "reservations") {
            let id = &case["id"];
            let n = case["byte_length"].as_u64().unwrap();
            let sizes = Preflight::new(n, envelope(&file, case)).unwrap();
            assert!(
                sizes.request <= case["max_message_bytes"].as_u64().unwrap(),
                "{id}"
            );
            let held = case["reservation_bytes"].as_u64().unwrap();
            assert_eq!(sizes.reservation, held, "{id}");
            assert!(case["rejected"].as_bool().unwrap(), "{id}");
            assert!(sizes.reservation > MAX_IN_FLIGHT_BYTES, "{id}");
            let error = &case["error"];
            assert_eq!(
                error["budget"],
                json!(BudgetName::InFlight.as_str()),
                "{id}"
            );
            assert_eq!(error["limit"], json!(MAX_IN_FLIGHT_BYTES), "{id}");
            assert_eq!(error["slopvac_code"], json!(EXTRACT_BUDGET), "{id}");
        }
    }

    #[test]
    fn the_preflight_of_the_largest_length_does_not_overflow() {
        let sizes = Preflight::new(9_007_199_254_740_991, 176).unwrap();
        assert_eq!(sizes.request, 12_009_599_006_321_500);
        assert_eq!(Preflight::new(u64::MAX, 0), None);
    }

    fn error_entry(code: i64, name: &str, data: &Value) -> Value {
        let mut data = data.clone();
        data["slopvac_code"] = json!(name);
        json!({"document": DOCUMENT_ID, "error": {"code": code, "message": "m", "data": data}})
    }

    #[rstest]
    #[case::declined(
        -32008,
        "binary-input-declined",
        json!({"reason": "variant-unsupported"}),
        Failure::Declined(DeclineReason::VariantUnsupported)
    )]
    #[case::unknown_format(
        -32008,
        "binary-input-declined",
        json!({"reason": "unknown-format"}),
        Failure::Declined(DeclineReason::UnknownFormat)
    )]
    #[case::malformed(-32009, "extract-malformed", json!({}), Failure::Malformed)]
    #[case::budget(
        -32010,
        "extract-budget",
        json!({"budget": "text", "limit": 33_554_432}),
        Failure::Budget { budget: BudgetName::Text, limit: 33_554_432 }
    )]
    #[case::encrypted(-32011, "binary-encrypted", json!({}), Failure::Encrypted)]
    fn each_binary_error_code_maps_to_its_failure(
        #[case] code: i64,
        #[case] name: &str,
        #[case] data: Value,
        #[case] failure: Failure,
    ) {
        let reply = decode_entry(&error_entry(code, name, &data)).unwrap();
        assert_eq!(checked(&Value::Null, 8, reply.clone()).unwrap(), reply);
        assert_eq!(reply, Reply::Failed(failure.clone()));
        assert_eq!(failure.code(), name);
        assert_eq!(failure.rpc_code(), code);
    }

    #[test]
    fn the_number_decides_the_failure_not_the_plugin_code() {
        let reply = decode_entry(&error_entry(-32009, "binary-encrypted", &json!({}))).unwrap();
        assert_eq!(reply, Reply::Failed(Failure::Malformed));
    }

    #[rstest]
    #[case::reason_missing(-32008, "binary-input-declined", json!({}))]
    #[case::reason_unknown(-32008, "binary-input-declined", json!({"reason": "too-big"}))]
    #[case::budget_missing(-32010, "extract-budget", json!({"limit": 1024}))]
    #[case::limit_missing(-32010, "extract-budget", json!({"budget": "part"}))]
    #[case::limit_negative(-32010, "extract-budget", json!({"budget": "part", "limit": -1}))]
    fn an_error_without_its_data_is_invalid_output(
        #[case] code: i64,
        #[case] name: &str,
        #[case] data: Value,
    ) {
        let error = decode_entry(&error_entry(code, name, &data)).unwrap_err();
        assert_eq!(error.slopvac_code(), "plugin-output-invalid", "{error}");
    }

    #[test]
    fn a_budget_failure_with_a_limit_that_is_not_its_value_is_invalid_output() {
        let entry = error_entry(
            -32010,
            "extract-budget",
            &json!({"budget": "part", "limit": 5}),
        );
        let reply = decode_entry(&entry).unwrap();
        let error = checked(&Value::Null, 8, reply).unwrap_err();
        assert_eq!(error.slopvac_code(), "plugin-output-invalid", "{error}");
    }

    #[test]
    fn another_error_code_stays_the_plugin_error() {
        let entry = error_entry(-32004, "message-too-large", &json!({}));
        let error = decode_entry(&entry).unwrap_err();
        assert!(matches!(error, PluginError::Rpc(_)), "{error:?}");
        assert_eq!(error.slopvac_code(), "message-too-large");
    }

    #[rstest]
    #[case::outcome_and_error(json!({"outcome": "empty"}))]
    #[case::segments_and_error(json!({"segments": []}))]
    #[case::unsupported_and_error(json!({"unsupported": []}))]
    fn an_entry_with_an_error_and_a_result_is_invalid_output(#[case] extra: Value) {
        let mut entry = error_entry(-32009, "extract-malformed", &json!({}));
        for (k, v) in extra.as_object().unwrap() {
            entry[k] = v.clone();
        }
        let error = decode_entry(&entry).unwrap_err();
        assert_eq!(error.slopvac_code(), "plugin-output-invalid", "{error}");
    }

    fn segment(locator: &str) -> Value {
        json!({"part": "word/document.xml", "locator": locator, "span": {"start": 0, "end": 4},
               "text": "Hello.", "context": "prose", "role": "body"})
    }

    #[rstest]
    #[case::unknown_outcome(json!({"outcome": "partial"}))]
    #[case::no_outcome(json!({"segments": [segment("a")]}))]
    #[case::segment_without_role(json!({"outcome": "extracted", "segments": [
        {"part": "p", "locator": "l", "span": {"start": 0, "end": 1}, "text": "t", "context": "prose"}
    ]}))]
    #[case::span_not_numbers(json!({"outcome": "extracted", "segments": [
        {"part": "p", "locator": "l", "span": {"start": "0", "end": 1}, "text": "t",
         "context": "prose", "role": "body"}
    ]}))]
    #[case::unsupported_locator_null(json!({"outcome": "empty", "unsupported": [
        {"part": "p", "locator": null}
    ]}))]
    #[case::unsupported_media_type_null(json!({"outcome": "empty", "unsupported": [
        {"part": "p", "media_type": null}
    ]}))]
    #[case::segment_kind_null(json!({"outcome": "extracted", "segments": [
        {"part": "p", "locator": "l", "span": {"start": 0, "end": 1}, "text": "t",
         "context": "prose", "role": "body", "kind": null}
    ]}))]
    fn a_malformed_result_entry_is_invalid_output(#[case] body: Value) {
        let mut entry = body;
        entry["document"] = json!(DOCUMENT_ID);
        let error = decode_entry(&entry).unwrap_err();
        assert_eq!(error.slopvac_code(), "plugin-output-invalid", "{error}");
    }

    #[rstest]
    #[case::extracted_without_segments(json!({"outcome": "extracted"}))]
    #[case::empty_with_segments(json!({"outcome": "empty", "segments": [segment("a")]}))]
    #[case::span_past_the_file(json!({"outcome": "extracted", "segments": [
        {"part": "p", "locator": "l", "span": {"start": 0, "end": 9}, "text": "t",
         "context": "prose", "role": "body"}
    ]}))]
    #[case::duplicate_locator(
        json!({"outcome": "extracted", "segments": [segment("a"), segment("a")]})
    )]
    #[case::unknown_kind(json!({"outcome": "extracted", "segments": [
        {"part": "p", "locator": "l", "span": {"start": 0, "end": 1}, "text": "t",
         "context": "prose", "role": "body", "kind": "attribute"}
    ]}))]
    fn an_outcome_the_validator_refuses_is_invalid_output(#[case] body: Value) {
        let mut entry = body;
        entry["document"] = json!(DOCUMENT_ID);
        let reply = decode_entry(&entry).unwrap();
        let error = checked(&Value::Null, 8, reply).unwrap_err();
        assert_eq!(error.slopvac_code(), "plugin-output-invalid", "{error}");
    }

    #[test]
    fn a_valid_read_keeps_its_segments_and_skipped_content() {
        let entry = json!({"document": DOCUMENT_ID, "outcome": "extracted", "x-extra": 1,
            "segments": [segment("a")],
            "unsupported": [{"part": "word/media/image1.emf", "media_type": "image/x-emf"}]});
        let reply = checked(&Value::Null, 8, decode_entry(&entry).unwrap()).unwrap();
        let Reply::Read(extraction) = reply else {
            panic!("a read");
        };
        assert_eq!(extraction.outcome, ReadOutcome::Extracted);
        assert_eq!(extraction.segments[0].text, "Hello.");
        assert_eq!(extraction.segments[0].span, ByteSpan::new(0, 4));
        let skipped = &extraction.unsupported[0];
        assert_eq!(skipped.media_type.as_deref(), Some("image/x-emf"));
        assert_eq!(skipped.locator, None);
    }

    #[test]
    fn a_segment_keeps_the_kind_it_was_sent() {
        let mut sent = segment("a");
        sent["kind"] = json!("element");
        let entry = json!({"document": DOCUMENT_ID, "outcome": "extracted", "segments": [sent]});
        let Reply::Read(extraction) =
            checked(&Value::Null, 8, decode_entry(&entry).unwrap()).unwrap()
        else {
            panic!("a read");
        };
        assert_eq!(extraction.segments[0].kind.as_deref(), Some("element"));
    }

    /// The sent locator of a `binary-locator-escape.json` case.
    fn locator_of(case: &Value) -> String {
        case["parts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                let c = p[0].as_str().unwrap();
                c.repeat(usize::try_from(p[1].as_u64().unwrap()).unwrap())
            })
            .collect()
    }

    #[test]
    fn the_locator_vectors_fail_or_pass_the_document_as_the_file_says() {
        let file: Value = serde_json::from_str(LOCATORS).unwrap();
        assert_eq!(file["escaped_limit"], json!(MAX_ESCAPED_LOCATOR_CHARS));
        for case in file["cases"].as_array().unwrap() {
            let id = &case["id"];
            let locator = locator_of(case);
            let sent = wide(locator.chars().count());
            assert_eq!(sent, case["sent_chars"].as_u64().unwrap(), "{id}");
            let entry = json!({"document": DOCUMENT_ID, "outcome": "extracted",
                "segments": [segment(&locator)]});
            let reply = checked(&Value::Null, 8, decode_entry(&entry).unwrap()).unwrap();
            let expected = &case["expected"];
            if expected == "accepted" {
                assert!(matches!(reply, Reply::Read(_)), "{id}");
                continue;
            }
            let Reply::Failed(failure) = reply else {
                panic!("{id}: refused");
            };
            assert_eq!(failure.code(), expected["code"].as_str().unwrap(), "{id}");
            assert_eq!(
                failure.rpc_code(),
                expected["error"].as_i64().unwrap(),
                "{id}"
            );
            let Failure::Budget { budget, limit } = &failure else {
                panic!("{id}: a budget failure");
            };
            assert_eq!(
                budget.as_str(),
                expected["budget"].as_str().unwrap(),
                "{id}"
            );
            assert_eq!(*limit, expected["limit"].as_u64().unwrap(), "{id}");
            assert_eq!(expected["exit"], json!(2), "{id}");
            assert_eq!(
                failure.disposition(),
                Disposition::Incomplete(EXTRACT_BUDGET),
                "{id}"
            );
        }
    }

    #[test]
    fn a_locator_over_the_sent_limit_fails_the_document_with_its_limit() {
        let entry = json!({"document": DOCUMENT_ID, "outcome": "extracted",
            "segments": [segment(&"a".repeat(1025))]});
        let reply = checked(&Value::Null, 8, decode_entry(&entry).unwrap()).unwrap();
        let locator = Failure::Budget {
            budget: BudgetName::Locator,
            limit: 1024,
        };
        assert_eq!(reply, Reply::Failed(locator));
    }

    const OUTCOMES: &str =
        include_str!("../../../schemas/v3/conformance/plugin-protocol/binary-outcomes.json");
    const UNKNOWN_FORMAT: &str =
        include_str!("../../../schemas/v3/conformance/plugin-protocol/binary-unknown-format.json");

    /// The file length a replayed entry is checked against. The outcome vectors give none, so
    /// no span or budget in them can depend on it.
    const ANY_LENGTH: u64 = u64::MAX;

    /// The codes that `reply` adds to the document's `unchecked` list, the `Reply` decoded and
    /// checked by the adapter.
    fn unchecked_of(path: &str, reply: Reply) -> Vec<&'static str> {
        let disposition = match reply {
            Reply::Failed(failure) => failure.disposition(),
            read => validate(ANY_LENGTH, read, Extractor::Plugin)
                .unwrap()
                .disposition(path),
        };
        match disposition {
            Disposition::Incomplete(code) => vec![code],
            _ => Vec::new(),
        }
    }

    #[test]
    fn the_outcome_vectors_decode_through_the_adapter_to_their_unchecked_codes() {
        let file: Value = serde_json::from_str(OUTCOMES).unwrap();
        let cases = rows(&file, "cases");
        assert_eq!(cases.len(), 10);
        for case in cases {
            let id = &case["id"];
            let reply = decode_entry(&case["result"])
                .and_then(|reply| checked(&Value::Null, ANY_LENGTH, reply))
                .unwrap_or_else(|e| panic!("{id}: {e}"));
            let error = case["result"].get("error");
            match (&reply, error) {
                (Reply::Failed(failure), Some(error)) => {
                    assert_eq!(failure.rpc_code(), error["code"].as_i64().unwrap(), "{id}");
                    assert_eq!(
                        json!([failure.code()]),
                        case["unchecked"],
                        "{id}: the failure's code"
                    );
                }
                (Reply::Read(_), None) => {}
                _ => panic!("{id}: the entry decoded to {reply:?}"),
            }
            let path = case["path"].as_str().unwrap();
            assert_eq!(json!(unchecked_of(path, reply)), case["unchecked"], "{id}");
        }
    }

    #[test]
    fn the_plugin_validator_vector_refuses_invalid_output_as_plugin_output_invalid() {
        let file: Value = serde_json::from_str(OUTCOMES).unwrap();
        let plugin: Vec<_> = rows(&file, "validator_cases")
            .iter()
            .filter(|case| case["source"] == "plugin")
            .collect();
        assert_eq!(plugin.len(), 1);
        for case in plugin {
            let entry = json!({"document": DOCUMENT_ID, "outcome": "extracted"});
            let error = checked(&Value::Null, 1, decode_entry(&entry).unwrap()).unwrap_err();
            assert!(matches!(error, PluginError::OutputInvalid(_)), "{error:?}");
            assert_eq!(json!(error.slopvac_code()), case["code"], "{}", case["id"]);
        }
    }

    #[test]
    fn the_unknown_format_vector_declines_its_document_through_the_adapter() {
        let file: Value = serde_json::from_str(UNKNOWN_FORMAT).unwrap();
        let declined = &file["declined_document"];
        let documents = rows(&file["request"]["params"], "documents");
        for entry in rows(&file["reply"], "results") {
            let id = &entry["document"];
            let sent = documents.iter().find(|d| d["id"] == *id).unwrap();
            let length = sent["byte_length"].as_u64().unwrap();
            let reply = checked(&Value::Null, length, decode_entry(entry).unwrap()).unwrap();
            if id == declined {
                let failure = Failure::Declined(DeclineReason::UnknownFormat);
                assert_eq!(
                    failure.disposition(),
                    Disposition::Incomplete(BINARY_INPUT_DECLINED)
                );
                assert_eq!(reply, Reply::Failed(failure), "{id}");
            } else {
                assert!(matches!(reply, Reply::Read(_)), "{id}");
            }
        }
    }
}
