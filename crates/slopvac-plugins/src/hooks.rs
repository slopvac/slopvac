//! Request and result types for the hooks, with the host-side validation.
//!
//! A plugin result is never trusted: spans, ids, edits and paths are checked before any other
//! code sees them (plugin-protocol.md sections 5 and 8). The wire types and the per-hook
//! validators live in the protocol core, [`slopvac_plugin::hooks`], which the plugin SDKs share;
//! this module renders the core's typed [`ReplyError`] through the host's message registry, so
//! a diagnostic reads as it did before the core held the rules.

use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use slopvac_plugin::ReplyError;
use slopvac_plugin::hooks::{self as core, CompletionsError, PathError};

use crate::error::{CompleteError, PluginError, Refusal, RpcError};
use crate::messages::host::{HostPhrase, HostText};
use crate::strict::Overflow;

pub use slopvac_plugin::hooks::{
    CompleteItem, CompleteRequest, Completion, Document, EditShape, Finding, FindingsDocument,
    FixEdit, RecipeAction, RecipeFile, RecipePaths, Rendered, Segment, Tag,
};
pub use slopvac_plugin::hooks::{ProviderTask, RELATIVE_PATH_PATTERN};
pub use slopvac_plugin::{MAX_EDITS_PER_DOCUMENT, MAX_INSERTED_BYTES, Span, is_kebab};

fn invalid(msg: impl Into<String>) -> PluginError {
    PluginError::OutputInvalid(Refusal::new(msg))
}

/// [`invalid`] for the value at `pointer`, relative to the value being parsed.
fn invalid_at(pointer: impl Into<String>, msg: impl Into<String>) -> PluginError {
    PluginError::OutputInvalid(Refusal::new(msg).at(pointer))
}

/// The index of `entry` in the `results` list of `result`, the place a per-entry error sits
/// below. `entry` is one of the values that [`match_entries`] returned for `result`.
pub(crate) fn entry_place(result: &Value, entry: &Value) -> String {
    result
        .get("results")
        .and_then(Value::as_array)
        .and_then(|all| all.iter().position(|e| std::ptr::eq(e, entry)))
        .map_or_else(String::new, |i| format!("/results/{i}"))
}

fn rpc_error(e: slopvac_plugin::WireError) -> RpcError {
    RpcError {
        code: e.code,
        message: e.message,
        plugin_code: e.slopvac_code,
        data: e.data,
    }
}

/// Parse a JSON-RPC error object (also used for per-entry errors).
///
/// # Errors
/// [`PluginError::OutputInvalid`] when a required field is missing or mistyped.
pub fn parse_error_object(v: &Value) -> Result<RpcError, PluginError> {
    Ok(rpc_error(slopvac_plugin::parse_error_object(v)?))
}

/// Match `results` entries to the sent document ids, by `key`.
///
/// Returns the entries in sent order. A missing, extra or duplicate entry
/// invalidates the whole result.
///
/// # Errors
/// [`PluginError::OutputInvalid`] on any mismatch.
pub fn match_entries<'a>(
    result: &'a Value,
    key: &str,
    sent: &[&str],
) -> Result<Vec<&'a Value>, PluginError> {
    Ok(slopvac_plugin::match_entries(result, key, sent)?)
}

/// The host's reason for a refused relative path.
fn path_text(e: &PathError) -> String {
    let phrase = match e {
        PathError::ReservedChar { character } => {
            return HostText::PathReservedChar {
                character: character.to_string(),
            }
            .to_string();
        }
        PathError::SegmentNotNormal { segment } => {
            return HostText::SegmentNotNormal {
                segment: segment.clone(),
            }
            .to_string();
        }
        PathError::ReservedName { segment } => {
            return HostText::ReservedName {
                segment: segment.clone(),
            }
            .to_string();
        }
        PathError::Empty => HostPhrase::PathEmpty,
        PathError::TooLong => HostPhrase::PathTooLong,
        PathError::Absolute => HostPhrase::PathAbsolute,
        PathError::Control => HostPhrase::PathControl,
        PathError::Drive => HostPhrase::PathDrive,
        PathError::Segments => HostPhrase::PathSegments,
        PathError::SegmentDotSpace => HostPhrase::SegmentDotSpace,
        other => return other.to_string(),
    };
    phrase.as_static().to_owned()
}

/// The host's text for a reply that breaks a core check. The core names the check; the host
/// renders it through its registry.
fn reply_text(e: &ReplyError) -> String {
    let text = match e {
        ReplyError::EntryKeyMissing { key } => HostText::EntryKeyMissing { key: key.clone() },
        ReplyError::ResultNotRequested { id } => HostText::ResultNotRequested { id: id.clone() },
        ReplyError::ResultDuplicate { id } => HostText::ResultDuplicate { id: id.clone() },
        ReplyError::ResultMissing { id } => HostText::ResultMissing { id: id.clone() },
        ReplyError::FieldNotArray { field } => HostText::FieldNotArray {
            field: field.clone(),
        },
        ReplyError::ParseFailed { what, error } => HostText::ParseFailed {
            what: what.clone(),
            error: error.clone(),
        },
        ReplyError::TagKind { kind } => HostText::TagKind { kind: kind.clone() },
        ReplyError::EditsExceed { count, max } => HostText::EditsExceed {
            count: *count,
            max: *max,
        },
        ReplyError::EditMissingFinding { finding } => {
            HostText::EditMissingFinding { finding: *finding }
        }
        ReplyError::EditOutsideFinding { index } => HostText::EditOutsideFinding { index: *index },
        ReplyError::InsertedExceed { inserted, cap } => HostText::InsertedExceed {
            inserted: *inserted,
            cap: *cap,
        },
        ReplyError::RecipePath { path, reason } => HostText::RecipePath {
            path: path.clone(),
            reason: path_text(reason),
        },
        ReplyError::RecipeNoContent { path } => HostText::RecipeNoContent { path: path.clone() },
        ReplyError::RecipePathTwice { path } => HostText::RecipePathTwice { path: path.clone() },
        other => return reply_phrase(other),
    };
    text.to_string()
}

/// The host's fixed text for a core check that carries no detail.
fn reply_phrase(e: &ReplyError) -> String {
    let phrase = match e {
        ReplyError::NonFinite => {
            return crate::messages::trust::StrictPhrase::NonFinite
                .as_static()
                .to_owned();
        }
        ReplyError::ErrorCodeMissing => HostPhrase::ErrorCodeMissing,
        ReplyError::ErrorMessageMissing => HostPhrase::ErrorMessageMissing,
        ReplyError::ErrorPluginCode => HostPhrase::ErrorPluginCode,
        ReplyError::ResultsMissing => HostPhrase::ResultsMissing,
        ReplyError::TagSpan => HostPhrase::TagSpan,
        ReplyError::TagConfidence => HostPhrase::TagConfidence,
        ReplyError::SegmentContext => HostPhrase::SegmentContext,
        ReplyError::SegmentSpan => HostPhrase::SegmentSpan,
        ReplyError::ScoreNotNumber => HostPhrase::ScoreNotNumber,
        ReplyError::ScoreNegative => HostPhrase::ScoreNegative,
        ReplyError::EditSpan => HostPhrase::EditSpan,
        ReplyError::EditsOverlap => HostPhrase::EditsOverlap,
        ReplyError::ProviderEntry => HostPhrase::ProviderEntry,
        ReplyError::FilesMissing => HostPhrase::FilesMissing,
        other => return other.to_string(),
    };
    phrase.as_static().to_owned()
}

impl From<ReplyError> for PluginError {
    fn from(e: ReplyError) -> Self {
        invalid_at(e.pointer(), reply_text(e.unplaced()))
    }
}

/// Run `read` on `v`, unless it reads a place in `overflow`, the out-of-range numbers at or
/// below `v`: such a value is invalid as non-finite (plugin-protocol.md section 2.2). A place
/// that `read` ignores, such as an extension field, leaves the value valid.
///
/// # Errors
/// [`PluginError::OutputInvalid`] for a non-finite number that `read` reads, and whatever
/// `read` returns.
pub(crate) fn checked<T>(
    v: &Value,
    overflow: &Overflow,
    read: impl Fn(&Value) -> Result<T, PluginError>,
) -> Result<T, PluginError> {
    slopvac_plugin::checked(v, overflow, read)
}

/// The error for a number that no finite `f64` holds, where a typed reader reads it, at `place`.
pub(crate) fn non_finite(place: &str) -> PluginError {
    invalid(crate::messages::trust::StrictPhrase::NonFinite.as_static()).under(place)
}

/// Decode `v` as `T` through [`crate::typed::from_value`], so a struct given as an array is
/// refused wherever the typed decoder reaches it (the `typed` module lists the shapes).
pub(crate) fn from<T: for<'de> Deserialize<'de>>(v: &Value, what: &str) -> Result<T, PluginError> {
    Ok(core::from(v, what)?)
}

/// How many tags one document entry holds, read before any of them is parsed.
///
/// # Errors
/// [`PluginError::OutputInvalid`] when `tags` is present and not an array.
pub fn tag_count(entry: &Value) -> Result<usize, PluginError> {
    Ok(core::tag_count(entry)?)
}

/// Parse and check the tags of one document entry.
///
/// # Errors
/// [`PluginError::OutputInvalid`] for a bad span, confidence or tag name.
pub fn parse_tags(entry: &Value, text: &str) -> Result<Vec<Tag>, PluginError> {
    Ok(core::parse_tags(entry, text)?)
}

/// Parse and check the segments of one document entry.
///
/// # Errors
/// [`PluginError::OutputInvalid`] for a bad context, a span outside the text, or segments that
/// are out of source order or overlap.
pub fn parse_segments(entry: &Value, text: &str) -> Result<Vec<Segment>, PluginError> {
    Ok(core::parse_segments(entry, text)?)
}

/// Parse a score entry. A missing score is `None`.
///
/// # Errors
/// [`PluginError::OutputInvalid`] for a negative or non-finite score.
pub fn parse_score(entry: &Value) -> Result<Option<f64>, PluginError> {
    Ok(core::parse_score(entry)?)
}

/// Parse and check the edits of one fixer entry against the sent document.
///
/// Every edit must name a sent finding and lie inside that finding's span,
/// endpoints included. Edits must not overlap; zero-width inserts at one
/// offset do not, and keep array order (the sort is stable). The count and inserted bytes
/// are capped. Any violation rejects every edit of the document.
///
/// # Errors
/// [`PluginError::OutputInvalid`] naming the first violation.
pub fn parse_edits(
    entry: &Value,
    text: &str,
    findings: &[Finding],
) -> Result<Vec<FixEdit>, PluginError> {
    Ok(core::parse_edits(entry, text, findings)?)
}

/// Parse the result of a renderer.
///
/// # Errors
/// [`PluginError::OutputInvalid`] when `output` or `media_type` is missing.
pub fn parse_rendered(result: &Value) -> Result<Rendered, PluginError> {
    Ok(core::parse_rendered(result)?)
}

/// Parse and check the result of a provider against the sent item ids.
///
/// # Errors
/// [`PluginError::OutputInvalid`] for a missing, extra or duplicate item.
pub fn parse_completions(
    result: &Value,
    sent: &[&str],
) -> Result<Vec<Result<Completion, RpcError>>, PluginError> {
    check_completions(result, sent).map_err(PluginError::from)
}

/// Check the result of a provider against the sent item ids, and say which stage refused it.
///
/// The entries come back in the order of `sent`, whatever order the plugin used.
///
/// # Errors
/// [`CompleteError::Refused`] when the result breaks plugin-protocol.md section 5.3: no
/// `results` list, an entry without an `item` string, an item that is missing, not requested or
/// repeated, or an entry without `error` that lacks `text` or a non-empty `model`.
/// [`CompleteError::Host`] for an entry whose error object is itself malformed.
pub fn check_completions(
    result: &Value,
    sent: &[&str],
) -> Result<Vec<Result<Completion, RpcError>>, CompleteError> {
    let entries = core::parse_completions(result, sent).map_err(|e| match e {
        CompletionsError::ErrorObject(e) => CompleteError::Host(e.into()),
        CompletionsError::Refused(e) => CompleteError::Refused(e.into()),
        other => CompleteError::Refused(invalid(other.to_string())),
    })?;
    Ok(entries.into_iter().map(|e| e.map_err(rpc_error)).collect())
}

/// Check a recipe path as text: relative, normal segments, no Windows tricks.
///
/// # Errors
/// The reason the path is refused.
pub fn check_relative_path(p: &str) -> Result<(), String> {
    core::check_relative_path(p).map_err(|e| path_text(&e))
}

/// Parse and check a recipe plan.
///
/// # Errors
/// [`PluginError::OutputInvalid`] for a bad path, action or missing content.
pub fn parse_recipe(result: &Value) -> Result<Vec<RecipeFile>, PluginError> {
    Ok(core::parse_recipe(result)?)
}

/// Resolve a recipe path under `root`, refusing any route that leaves it.
///
/// Every existing component is checked: a symlink must resolve inside the
/// canonical root. This is a check at one moment. Applying the plan needs the
/// no-follow writes described in the threat model (O6).
///
/// # Errors
/// The reason the target is refused.
pub fn resolve_in_root(root: &Path, rel: &str) -> Result<PathBuf, String> {
    check_relative_path(rel)?;
    let root = root.canonicalize().map_err(|e| {
        HostText::ProjectRoot {
            error: e.to_string(),
        }
        .to_string()
    })?;
    let mut cur = root.clone();
    let mut rest = rel.split('/');
    for seg in rest.by_ref() {
        cur.push(seg);
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => {
                let resolved = cur.canonicalize().map_err(|e| {
                    HostText::Symlink {
                        path: cur.display().to_string(),
                        error: e.to_string(),
                    }
                    .to_string()
                })?;
                if !resolved.starts_with(&root) {
                    return Err(HostText::LeavesRoot {
                        path: rel.to_owned(),
                    }
                    .to_string());
                }
                cur = resolved;
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                cur.extend(rest);
                break;
            }
            Err(e) => {
                return Err(HostText::PathError {
                    path: cur.display().to_string(),
                    error: e.to_string(),
                }
                .to_string());
            }
        }
    }
    Ok(cur)
}

/// The path a plugin sees for a document (section 8.1).
///
/// `None` is standard input and gives `<stdin>`. A path under `root` becomes
/// root-relative with `/` separators. Any other path becomes
/// `<external>/<file name>`.
#[must_use]
pub fn plugin_path(root: &Path, path: Option<&Path>) -> String {
    let Some(path) = path else {
        return "<stdin>".to_owned();
    };
    if let Ok(rel) = path.strip_prefix(root) {
        let parts: Vec<String> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        if !parts.is_empty() && !rel.components().any(|c| matches!(c, Component::ParentDir)) {
            return parts.join("/");
        }
    }
    let name = path
        .file_name()
        .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned());
    format!("<external>/{name}")
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use serde_json::json;

    use super::*;

    fn finding(start: u64, end: u64) -> Finding {
        Finding {
            rule: "core:x".into(),
            severity: "warning".into(),
            span: Span { end, start },
            message: "m".into(),
        }
    }

    #[rstest]
    #[case::output_not_a_string(json!({"output": 7, "media_type": "text/plain"}))]
    #[case::no_media_type(json!({"output": "x"}))]
    #[case::no_output(json!({"media_type": "text/plain"}))]
    fn a_render_result_that_breaks_the_shape_is_plugin_output_invalid(#[case] result: Value) {
        let error = parse_rendered(&result).unwrap_err();

        assert_eq!(error.slopvac_code(), "plugin-output-invalid");
    }

    #[test]
    fn a_render_result_with_output_and_media_type_parses() {
        let rendered = parse_rendered(&json!({"output": "x", "media_type": "text/html"}));

        assert_eq!(rendered.unwrap().output, "x");
    }

    #[test]
    fn an_explicit_null_is_invalid_where_an_absent_field_is_empty() {
        let f = [finding(0, 2)];
        assert_eq!(parse_tags(&json!({}), "ab").unwrap(), vec![]);
        assert_eq!(parse_segments(&json!({}), "ab").unwrap(), vec![]);
        assert_eq!(parse_edits(&json!({}), "ab", &f).unwrap(), vec![]);
        assert_eq!(parse_score(&json!({})).unwrap(), None);
        let null = |k: &str| json!({ k: null });
        assert!(parse_tags(&null("tags"), "ab").is_err());
        assert!(parse_segments(&null("segments"), "ab").is_err());
        assert!(parse_edits(&null("edits"), "ab", &f).is_err());
        assert!(parse_score(&null("score")).is_err());
    }

    #[test]
    fn an_out_of_range_score_fails_its_entry_and_extension_data_does_not() {
        let read = |text: &[u8]| {
            let (entry, overflow) = crate::strict::parse_wire(text).unwrap();
            checked(&entry, &overflow, parse_score)
        };
        let err = read(br#"{"score":1e999,"text":"1e999"}"#).unwrap_err();
        assert!(err.to_string().contains("non-finite"), "{err}");
        assert_eq!(read(br#"{"score":2.5,"x":1e999}"#).unwrap(), Some(2.5));
        assert_eq!(
            read(br#"{"score":2.5,"x":{"slopvac-number-out-of-range":"1e999"}}"#).unwrap(),
            Some(2.5)
        );
    }

    #[test]
    fn a_segment_reads_its_typed_fields_and_ignores_its_extensions() {
        let read = |text: &[u8]| {
            let (entry, overflow) = crate::strict::parse_wire(text).unwrap();
            checked(&entry, &overflow, |e| parse_segments(e, "abc"))
        };
        let seg = r#"{"span":{"start":0,"end":1},"context":"prose""#;
        for ext in [
            r#""x-meta":{"slopvac-number-out-of-range":"1e999"}"#,
            r#""x-meta":{"deep":[1e999]}"#,
        ] {
            let text = format!(r#"{{"segments":[{seg},{ext}}}]}}"#);
            assert_eq!(read(text.as_bytes()).unwrap().len(), 1, "{text}");
        }
        for typed in [
            format!(r#"{seg},"text":1e999}}"#),
            r#"{"span":{"start":0,"end":1e999},"context":"prose"}"#.to_owned(),
        ] {
            let text = format!(r#"{{"segments":[{typed}]}}"#);
            assert!(read(text.as_bytes()).is_err(), "{text}");
        }
    }

    #[test]
    fn segments_must_be_in_source_order_and_may_touch_but_not_overlap() {
        let segments = |spans: &[(u64, u64)]| {
            let list: Vec<Value> = spans
                .iter()
                .map(|(a, b)| json!({"span": {"start": a, "end": b}, "context": "prose"}))
                .collect();
            parse_segments(&json!({ "segments": list }), "abcdefgh")
        };
        assert!(segments(&[(0, 4), (4, 8)]).is_ok());
        assert!(segments(&[(2, 2), (2, 4)]).is_ok());
        assert!(segments(&[(0, 5), (4, 8)]).is_err());
        assert!(segments(&[(4, 8), (0, 4)]).is_err());
    }

    #[test]
    fn an_explicit_null_segment_text_or_recipe_content_is_invalid() {
        let seg = |extra: Value| {
            let mut s = json!({"span": {"start": 0, "end": 2}, "context": "prose"});
            s.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            parse_segments(&json!({ "segments": [s] }), "ab")
        };
        assert_eq!(seg(json!({})).unwrap()[0].text, None);
        assert_eq!(
            seg(json!({"text": "AB"})).unwrap()[0].text.as_deref(),
            Some("AB")
        );
        assert!(seg(json!({"text": null})).is_err());
        let recipe = |file: Value| parse_recipe(&json!({ "files": [file] }));
        assert_eq!(
            recipe(json!({"path": "a", "action": "remove"})).unwrap()[0].content,
            None
        );
        assert!(recipe(json!({"path": "a", "action": "remove", "content": null})).is_err());
    }

    #[test]
    fn spans_must_sit_on_character_boundaries_inside_the_text() {
        let text = "aé"; // bytes: a, 0xC3, 0xA9
        let ok = |s, e| Span { start: s, end: e }.fits(text);
        assert!(ok(0, 3));
        assert!(ok(1, 3));
        assert!(ok(3, 3));
        assert!(!ok(0, 4));
        assert!(!ok(2, 3), "inside the two-byte character");
        assert!(!ok(3, 1), "reversed");
    }

    #[test]
    fn tags_with_bad_spans_or_confidence_are_invalid() {
        let good = json!({"tags": [{"kind":"code-fence","span":{"start":0,"end":2},"confidence":1,"evidence":"e"}]});
        assert_eq!(parse_tags(&good, "ab").unwrap().len(), 1);
        for bad in [
            json!({"tags": [{"kind":"code-fence","span":{"start":0,"end":9},"confidence":1,"evidence":"e"}]}),
            json!({"tags": [{"kind":"code-fence","span":{"start":0,"end":1},"confidence":1.5,"evidence":"e"}]}),
            json!({"tags": [{"kind":"Code","span":{"start":0,"end":1},"confidence":1,"evidence":"e"}]}),
            json!({"tags": [{"kind":"code-fence","span":{"start":-1,"end":1},"confidence":1,"evidence":"e"}]}),
            json!({"tags": [{"kind":"code-fence","span":{"start":0,"end":1},"confidence":1}]}),
        ] {
            assert_eq!(
                parse_tags(&bad, "ab").unwrap_err().slopvac_code(),
                "plugin-output-invalid"
            );
        }
    }

    #[test]
    fn unknown_and_extension_fields_are_ignored() {
        let v = json!({"tags": [{"kind":"code-fence","span":{"start":0,"end":1,"x-a":1},"confidence":0.5,"evidence":"e","x-b":{}, "new":1}], "extra": 1});
        assert_eq!(parse_tags(&v, "ab").unwrap().len(), 1);
    }

    #[test]
    fn entries_must_match_the_sent_ids_exactly() {
        let sent = ["a", "b"];
        let ok = json!({"results": [{"document":"b"},{"document":"a"}]});
        assert_eq!(match_entries(&ok, "document", &sent).unwrap().len(), 2);
        for bad in [
            json!({"results": [{"document":"a"}]}),
            json!({"results": [{"document":"a"},{"document":"b"},{"document":"c"}]}),
            json!({"results": [{"document":"a"},{"document":"a"},{"document":"b"}]}),
            json!({"results": [{"document":"a"},{"nope":"b"}]}),
            json!({}),
        ] {
            assert!(match_entries(&bad, "document", &sent).is_err(), "{bad}");
        }
    }

    #[test]
    fn edits_inside_the_finding_span_are_accepted_including_endpoints() {
        let text = "0123456789";
        let findings = [finding(2, 6)];
        for (s, e) in [(2, 2), (6, 6), (2, 6), (3, 4)] {
            let v = json!({"edits": [{"finding":0,"span":{"start":s,"end":e},"text":"x"}]});
            assert!(parse_edits(&v, text, &findings).is_ok(), "{s}..{e}");
        }
    }

    #[test]
    fn edits_outside_the_finding_or_naming_nothing_reject_the_document() {
        let text = "0123456789";
        let findings = [finding(2, 6)];
        for (f, s, e) in [
            (0, 1, 1),
            (0, 7, 7),
            (0, 1, 3),
            (0, 0, 10),
            (1, 2, 3),
            (-1i64, 2, 3),
        ] {
            let v = json!({"edits": [{"finding":f,"span":{"start":s,"end":e},"text":"x"}]});
            assert!(parse_edits(&v, text, &findings).is_err(), "{f} {s}..{e}");
        }
    }

    #[test]
    fn overlapping_edits_are_rejected_and_touching_ones_are_not() {
        let text = "0123456789";
        let findings = [finding(0, 10)];
        let edit = |s: u64, e: u64| json!({"finding":0,"span":{"start":s,"end":e},"text":"x"});
        let ok = json!({"edits": [edit(0, 3), edit(3, 5), edit(5, 5)]});
        assert!(parse_edits(&ok, text, &findings).is_ok());
        for bad in [
            json!({"edits": [edit(0, 4), edit(3, 5)]}),
            json!({"edits": [edit(0, 4), edit(2, 2)]}),
        ] {
            assert!(parse_edits(&bad, text, &findings).is_err(), "{bad}");
        }
    }

    #[test]
    fn edit_count_and_inserted_bytes_are_capped() {
        let text = "x".repeat(10);
        let findings = [finding(0, 10)];
        let one = |t: &str, s: u64| json!({"finding":0,"span":{"start":s,"end":s},"text":t});
        // 4 * 10 + 4096 = 4136 byte cap.
        assert!(
            parse_edits(
                &json!({"edits":[one(&"y".repeat(4136), 0)]}),
                &text,
                &findings
            )
            .is_ok()
        );
        assert!(
            parse_edits(
                &json!({"edits":[one(&"y".repeat(4137), 0)]}),
                &text,
                &findings
            )
            .is_err()
        );
        let many: Vec<Value> = (0..1001).map(|_| one("", 0)).collect();
        let err = parse_edits(&json!({ "edits": many }), &text, &findings).unwrap_err();
        assert!(err.to_string().contains("1001"), "{err}");
    }

    #[test]
    fn provider_entries_must_match_and_carry_text_and_model() {
        let sent = ["i1", "i2"];
        let ok = json!({"results":[
            {"item":"i1","text":"t","model":"m"},
            {"item":"i2","error":{"code":-32007,"message":"off","data":{"slopvac_code":"offline"}}}]});
        let out = parse_completions(&ok, &sent).unwrap();
        assert!(out[0].is_ok() && out[1].is_err());
        for bad in [
            json!({"results":[{"item":"i1","text":"t","model":"m"}]}),
            json!({"results":[{"item":"i1","text":"t","model":"m"},{"item":"i2","text":"t","model":"m"},{"item":"i3","text":"t","model":"m"}]}),
            json!({"results":[{"item":"i1","text":"t","model":"m"},{"item":"i1","text":"t","model":"m"},{"item":"i2","text":"t","model":"m"}]}),
            json!({"results":[{"item":"i1","text":"t"},{"item":"i2","text":"t","model":"m"}]}),
        ] {
            assert!(parse_completions(&bad, &sent).is_err(), "{bad}");
        }
    }

    /// The result check is the one stage that `review` reports under its own code, so each
    /// refusal must say which stage it came from.
    #[test]
    fn a_completion_refusal_names_the_stage_that_refused_it() {
        let sent = ["i1", "i2"];
        let ok = |i: &str| json!({"item": i, "text": "t", "model": "m"});
        for refused in [
            json!({"results": "none"}),
            json!({"results": [ok("i1")]}),
            json!({"results": [ok("i1"), ok("i2"), ok("i3")]}),
            json!({"results": [ok("i1"), ok("i1"), ok("i2")]}),
            json!({"results": [ok("i1"), {"item": "i2", "model": "m"}]}),
            json!({"results": [ok("i1"), {"item": "i2", "text": "t", "model": ""}]}),
        ] {
            let err = check_completions(&refused, &sent).unwrap_err();
            assert!(
                matches!(err, CompleteError::Refused(_)),
                "{refused}: {err:?}"
            );
            assert_eq!(
                PluginError::from(err).slopvac_code(),
                "plugin-output-invalid"
            );
        }
        let malformed_error =
            json!({"results": [ok("i1"), {"item": "i2", "error": {"message": "m"}}]});
        let err = check_completions(&malformed_error, &sent).unwrap_err();
        assert!(matches!(err, CompleteError::Host(_)), "{err:?}");
        // An error entry needs no model, and the entries follow the sent order.
        let error_entry = json!({"item": "i1", "error": {"code": -32603, "message": "m", "data": {"slopvac_code": "internal-error"}}});
        let out = check_completions(&json!({"results": [ok("i2"), error_entry]}), &sent).unwrap();
        assert_eq!(out[0].as_ref().unwrap_err().code_name(), "internal-error");
        assert_eq!(out[1].as_ref().unwrap().item, "i2");
    }

    #[test]
    fn recipe_paths_that_escape_or_hide_are_refused() {
        for bad in [
            "/etc/passwd",
            "../x",
            "a/../x",
            "C:/x",
            "c:x",
            "a\\b",
            "",
            "a//b",
            "./a",
            "a/.",
            "con",
            "dir/NUL.txt",
            "trail.",
            "sp ace ",
            "nul\0",
            "a:b",
            "file.txt:stream",
            "dir/a:$DATA",
            "a<b",
            "a>b",
            "a\"b",
            "a|b",
            "a?b",
            "a*b",
            "com\u{b9}",
            "COM\u{b2}",
            "dir/com\u{b3}.txt",
            "LPT\u{b9}",
            "lpt\u{b2}.log",
            "Lpt\u{b3}",
        ] {
            assert!(check_relative_path(bad).is_err(), "{bad:?}");
            let plan = json!({"files": [{"path": bad, "action": "remove"}]});
            let err = parse_recipe(&plan).unwrap_err();
            assert!(
                matches!(err, PluginError::OutputInvalid(_)),
                "{bad:?}: {err}"
            );
        }
        for good in ["AGENTS.md", ".claude/settings.json", "a/b/c.txt"] {
            assert!(check_relative_path(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn recipe_needs_content_for_write_and_a_known_action() {
        assert!(parse_recipe(&json!({"files":[{"path":"a","action":"write","content":"x"},{"path":"b","action":"remove"}]})).is_ok());
        assert!(parse_recipe(&json!({"files":[{"path":"a","action":"write"}]})).is_err());
        assert!(parse_recipe(&json!({"files":[{"path":"a","action":"chmod"}]})).is_err());
        assert!(
            parse_recipe(
                &json!({"files":[{"path":"a","action":"remove"},{"path":"A","action":"remove"}]})
            )
            .is_err()
        );
    }

    #[rstest]
    #[case::ascii_case("a", "A")]
    #[case::sharp_s("stra\u{df}e", "STRASSE")]
    #[case::normalization("caf\u{e9}", "cafe\u{301}")]
    #[case::soft_hyphen("a\u{ad}b", "ab")]
    #[case::dotless_i("I", "\u{131}")]
    fn recipe_paths_that_fold_to_one_key_are_refused(#[case] a: &str, #[case] b: &str) {
        let plan = json!({"files":[
            {"path": a, "action": "remove"},
            {"path": b, "action": "remove"},
        ]});
        let err = parse_recipe(&plan).unwrap_err();
        let want = HostText::RecipePathTwice { path: b.into() }.to_string();
        assert!(
            matches!(&err, PluginError::OutputInvalid(m) if m.reason == want && m.pointer == "/files/1/path"),
            "{a:?} vs {b:?}: {err}"
        );
    }

    #[test]
    fn recipe_paths_with_distinct_keys_are_accepted() {
        let apart =
            json!({"files":[{"path":"a","action":"remove"},{"path":"b","action":"remove"}]});
        assert!(parse_recipe(&apart).is_ok());
    }

    #[test]
    fn plugin_path_forms() {
        let root = Path::new("/proj");
        assert_eq!(plugin_path(root, None), "<stdin>");
        assert_eq!(
            plugin_path(root, Some(Path::new("/proj/docs/a.md"))),
            "docs/a.md"
        );
        assert_eq!(
            plugin_path(root, Some(Path::new("/home/me/x/b.md"))),
            "<external>/b.md"
        );
        assert_eq!(
            plugin_path(root, Some(Path::new("/proj"))),
            "<external>/proj"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_leaving_the_root_is_refused() {
        let base = std::env::temp_dir().join(format!("slopvac-resolve-{}", std::process::id()));
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("inner")).unwrap();
        let refused = resolve_in_root(&root, "link/file.txt");
        let inside = resolve_in_root(&root, "inner/file.txt");
        let new_path = resolve_in_root(&root, "new/dir/file.txt");
        std::fs::remove_dir_all(&base).unwrap();
        assert!(refused.unwrap_err().contains("leaves the project root"));
        assert!(inside.unwrap().ends_with("real/file.txt"));
        assert!(new_path.is_ok());
    }
}
