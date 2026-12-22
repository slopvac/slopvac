//! The `schemas/v3/conformance/plugin-protocol` corpus, one test per file, run through the
//! host's own decode and strict checks: `strict::parse`, `check_envelope`, the
//! `InitializeResult` and `PluginDeclaration` types, `parse_error_object` and the `hooks` result
//! parsers.
//!
//! Every `valid/` file must be accepted. Every `invalid/` file must be rejected, and the
//! rejection must name the field that `invalid/cases.toml` gives as the instance location.
//! Host errors carry no JSON Pointer, so the test checks that the diagnostic text contains the
//! field name at the pointer (see [`needle`]).
//!
//! Two kinds of file, as in `docs/contract/README.md`:
//! - `<Def>--<name>.json` is an instance of `#/$defs/<Def>`. [`DEFS`] maps each `<Def>` to the
//!   host entry that decodes it.
//! - Any other file is one whole JSON-RPC message, read as a frame body without framing.
//!
//! Two tables name files that the host does not decode, each by exact file name:
//! - [`HOST_BUILT`]: messages the host builds and sends, the `binary-extract-*` requests among
//!   them. It never reads them, so it has nothing to accept or reject. The schema corpus run
//!   (`tests/contract/test_schemas.py`) covers them.
//! - [`SCHEMA_INVALID_HOST_IGNORES`]: replies that the schema refuses and the host drops.
//!
//! The inventory tests check that every corpus file is decoded or listed in exactly one table,
//! and that every listed name exists. Every file outside the tables must behave as
//! `invalid/cases.toml` says. No case is marked expected-fail.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::Value;
use slopvac_extract::{Failure, Reply};

use crate::PluginError;
use crate::binary::{checked, decode_entry};
use crate::hooks::{
    Finding, Span, match_entries, parse_completions, parse_edits, parse_error_object, parse_recipe,
    parse_rendered, parse_score, parse_segments, parse_tags,
};
use crate::host::{Envelope, check_envelope};
use crate::protocol::{InitializeResult, PluginDeclaration};
use crate::strict;

fn corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3/conformance/plugin-protocol")
}

fn cases() -> toml::Table {
    toml::from_str(&fs::read_to_string(corpus().join("invalid/cases.toml")).expect("cases.toml"))
        .expect("cases.toml parses")
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .expect("file name")
        .to_string_lossy()
        .into_owned()
}

/// The corpus directory (`valid` or `invalid`) that holds `path`.
fn dir_name(path: &Path) -> String {
    file_name(path.parent().expect("parent dir"))
}

/// How the host decodes one kind of instance.
#[derive(Clone, Copy, Debug)]
enum Decoder {
    /// `serde_json::from_value::<InitializeResult>`, as the handshake does.
    InitializeResult,
    /// `serde_json::from_value::<PluginDeclaration>`, as the manifest reader does.
    PluginDeclaration,
    /// `match_entries` on `document`, then `parse_error_object` or `parse_tags` per entry.
    TagResult,
    /// `match_entries` on `document`, then `parse_error_object` or `parse_segments`.
    ExtractResult,
    /// `match_entries` on `document`, then `parse_error_object` or `parse_edits`.
    FixResult,
    /// `match_entries` on `document`, then `parse_error_object` or `parse_score`.
    ScoreResult,
    /// `parse_completions`.
    CompleteResult,
    /// `parse_recipe`.
    RecipeResult,
    /// `parse_rendered`.
    RenderResult,
    /// The host builds this kind. Its files sit in [`HOST_BUILT`].
    HostBuilt,
    /// `match_entries` on `document`, then the binary adapter's `decode_entry` and `checked`
    /// per entry.
    BinaryExtractResult,
}

/// Each `#/$defs/<Def>` in the corpus and the host entry that decodes it.
const DEFS: &[(&str, Decoder)] = &[
    ("InitializeResult", Decoder::InitializeResult),
    ("PluginDeclaration", Decoder::PluginDeclaration),
    ("TagResult", Decoder::TagResult),
    ("ExtractResult", Decoder::ExtractResult),
    ("FixResult", Decoder::FixResult),
    ("ScoreResult", Decoder::ScoreResult),
    ("CompleteResult", Decoder::CompleteResult),
    ("RecipeResult", Decoder::RecipeResult),
    ("RenderResult", Decoder::RenderResult),
    // The host sends `initialize` params from a `json!` literal and never reads them back.
    ("InitializeParams", Decoder::HostBuilt),
    ("BinaryExtractResult", Decoder::BinaryExtractResult),
];

/// The result type of the request that a `response-*.json` file answers. The method comes from
/// the file name. `response-shutdown.json` answers `null`.
const RESPONSES: &[(&str, Option<Decoder>)] = &[
    ("response-initialize.json", Some(Decoder::InitializeResult)),
    ("response-shutdown.json", None),
    // Answers a `tagger/tag` request (id 2 in `request-tag.json`).
    (
        "response-unknown-result-fields.json",
        Some(Decoder::TagResult),
    ),
];

/// Host-built, not host-decoded: messages from the host to a plugin. The host builds and sends
/// them (`Plugin::call`, the handshake, `$/cancelRequest`) and has no reader for them, and the
/// outgoing types get no `Deserialize`. Each entry is `(directory, file name)`.
const HOST_BUILT: &[(&str, &str)] = &[
    ("invalid", "id-fraction.json"),
    ("invalid", "id-string.json"),
    ("invalid", "id-zero.json"),
    ("invalid", "notification-with-id.json"),
    ("invalid", "request-without-id.json"),
    ("valid", "InitializeParams--minimal-range.json"),
    ("valid", "InitializeParams--unknown-fields-ignored.json"),
    ("valid", "notification-cancel.json"),
    ("valid", "notification-exit.json"),
    ("valid", "notification-initialized-empty-params.json"),
    ("valid", "notification-initialized.json"),
    ("valid", "request-binary-extract-empty-file.json"),
    ("valid", "request-binary-extract-media-type-1024.json"),
    ("valid", "request-binary-extract-one-padding.json"),
    ("valid", "request-binary-extract-ppsm.json"),
    ("valid", "request-binary-extract-ppsx.json"),
    ("valid", "request-binary-extract.json"),
    ("valid", "request-complete.json"),
    ("valid", "request-extract.json"),
    ("valid", "request-fix.json"),
    ("valid", "request-initialize.json"),
    ("valid", "request-max-id.json"),
    ("valid", "request-recipe.json"),
    ("valid", "request-render.json"),
    ("valid", "request-score.json"),
    ("valid", "request-shutdown.json"),
    ("valid", "request-tag.json"),
    ("valid", "request-unknown-fields.json"),
    ("valid", "request-unknown-method.json"),
    ("invalid", "cancel-with-request-id.json"),
    ("invalid", "cancel-without-id.json"),
    ("invalid", "complete-unknown-task.json"),
    ("invalid", "complete-without-model.json"),
    ("invalid", "fix-bad-severity.json"),
    ("invalid", "fix-without-findings.json"),
    ("invalid", "initialize-feature-trailing-newline.json"),
    ("invalid", "initialize-feature-uppercase.json"),
    ("invalid", "initialize-missing-limits.json"),
    ("invalid", "initialize-missing-params.json"),
    ("invalid", "initialize-small-max-message.json"),
    ("invalid", "initialize-version-zero.json"),
    ("invalid", "render-report-wrong-version.json"),
    ("invalid", "tag-absolute-path.json"),
    ("invalid", "tag-drive-path.json"),
    ("invalid", "tag-duplicate-document.json"),
    ("invalid", "tag-empty-batch.json"),
    ("invalid", "tag-hook-id-trailing-newline.json"),
    ("invalid", "tag-hook-id-uppercase.json"),
    ("invalid", "tag-parent-path.json"),
    ("invalid", "tag-path-trailing-newline.json"),
    ("invalid", "binary-extract-bytes-line-break.json"),
    ("invalid", "binary-extract-bytes-trailing-lf.json"),
    ("invalid", "binary-extract-bytes-unpadded.json"),
    ("invalid", "binary-extract-bytes-urlsafe.json"),
    ("invalid", "binary-extract-empty-batch.json"),
    ("invalid", "binary-extract-format-trailing-lf.json"),
    ("invalid", "binary-extract-format-uppercase.json"),
    ("invalid", "binary-extract-media-type-too-long.json"),
    ("invalid", "binary-extract-negative-byte-length.json"),
    ("invalid", "binary-extract-path-trailing-dotdot.json"),
    ("invalid", "binary-extract-path-trailing-lf.json"),
    ("invalid", "binary-extract-text-document.json"),
    ("invalid", "binary-extract-without-byte-length.json"),
    ("invalid", "binary-extract-without-format.json"),
];

/// Schema-invalid, host ignores per plugin-protocol.md section 6.1: replies that the schema
/// refuses but the host drops without a failure. [`host_drops_a_null_id_reply`] pins the
/// outcome. Each entry is `(directory, file name)`.
const SCHEMA_INVALID_HOST_IGNORES: &[(&str, &str)] =
    &[("invalid", "response-null-id-success.json")];

/// Invalid files that the host refuses through the budget check, not the schema pattern: the
/// validator turns the successful reply into `extract-budget` for the field that `cases.toml`
/// names (plugin-protocol.md section 5.5.4, lines 276-278). Each entry is `(directory, file
/// name)`. The files stay decoded; the table only permits this one refusal for them.
const BUDGET_REFUSED: &[(&str, &str)] = &[
    ("invalid", "BinaryExtractResult--locator-too-long.json"),
    (
        "invalid",
        "BinaryExtractResult--locator-1024-trailing-lf.json",
    ),
    ("invalid", "BinaryExtractResult--part-too-long.json"),
];

/// Error codes of plugin-protocol.md section 10, worked out from the document's table.
const DOCUMENTED_CODES: &[(i64, &str)] = &[
    (-32700, "parse-error"),
    (-32600, "invalid-request"),
    (-32601, "method-not-found"),
    (-32602, "invalid-params"),
    (-32603, "internal-error"),
    (-32001, "protocol-version-unsupported"),
    (-32002, "required-feature-missing"),
    (-32003, "not-initialized"),
    (-32004, "message-too-large"),
    (-32005, "request-cancelled"),
    (-32006, "document-invalid"),
    (-32007, "offline"),
];

fn def_of(name: &str) -> Option<&str> {
    name.split_once("--").map(|(def, _)| def)
}

fn lookup<T: Copy>(table: &[(&str, T)], key: &str) -> Option<T> {
    table.iter().find(|(k, _)| *k == key).map(|(_, d)| *d)
}

fn listed(table: &[(&str, &str)], dir: &str, name: &str) -> bool {
    table.iter().any(|(d, n)| *d == dir && *n == name)
}

const TABLES: [&[(&str, &str)]; 2] = [HOST_BUILT, SCHEMA_INVALID_HOST_IGNORES];

fn in_a_table(dir: &str, name: &str) -> bool {
    TABLES.iter().any(|t| listed(t, dir, name))
}

/// Every `span` bound in `v`, to build a document long enough for the spans of an instance.
fn longest_span(v: &Value) -> u64 {
    match v {
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| match (k.as_str(), v) {
                ("span", Value::Object(s)) => ["start", "end"]
                    .iter()
                    .filter_map(|b| s.get(*b).and_then(Value::as_u64))
                    .max()
                    .unwrap_or(0),
                _ => longest_span(v),
            })
            .max()
            .unwrap_or(0),
        Value::Array(a) => a.iter().map(longest_span).max().unwrap_or(0),
        _ => 0,
    }
}

fn sent_ids<'a>(result: &'a Value, key: &str) -> Vec<&'a str> {
    result
        .get("results")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|e| e.get(key).and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default()
}

/// What the host does with the entries of a per-document result: match them to the sent ids,
/// then read a per-entry error or parse the entry.
fn per_document(
    result: &Value,
    parse: &dyn Fn(&Value) -> Result<(), PluginError>,
) -> Result<(), PluginError> {
    let ids = sent_ids(result, "document");
    per_document_entry(result, &ids, &|entry| match entry.get("error") {
        Some(e) => parse_error_object(e).map(drop),
        None => parse(entry),
    })
}

/// `match_entries` on `document`, then `each` for every matched entry.
fn per_document_entry(
    result: &Value,
    ids: &[&str],
    each: &dyn Fn(&Value) -> Result<(), PluginError>,
) -> Result<(), PluginError> {
    match_entries(result, "document", ids)?
        .into_iter()
        .try_for_each(each)
}

/// The host's decode of one binary result entry for a file `length` bytes long.
fn binary_entry(entry: &Value, length: u64, budget_field: Option<&str>) -> Result<(), PluginError> {
    let reply = match decode_entry(entry) {
        // A per-document error outside the four of section 5.5.4 is a valid reply that never
        // reaches the validator.
        Err(PluginError::Rpc(_)) => return Ok(()),
        decoded => decoded?,
    };
    // Production calls `checked` for every decoded reply, so a failure the plugin sent is
    // validated too: a mismatched budget limit is refused.
    let sent = matches!(reply, Reply::Failed(_));
    match checked(length, reply)? {
        Reply::Failed(Failure::Budget { budget, limit }) if !sent => {
            if budget_field == Some(budget.as_str()) {
                // Corpus-test text that never reaches a user (this is a cfg(test) module).
                // ast-grep-ignore: user-text-literal
                Err(PluginError::OutputInvalid(format!(
                    "extract-budget: the `{}` budget of {limit} is exceeded",
                    budget.as_str()
                )))
            } else {
                // No field name here: a stray budget failure must not match a `cases.toml`
                // pointer by its text.
                Err(PluginError::OutputInvalid(
                    "the validator produced an extract-budget failure that the file does not \
                     expect"
                        .to_owned(),
                ))
            }
        }
        _ => Ok(()),
    }
}

/// `budget_field` is the last field of the `cases.toml` pointer for a file in
/// [`BUDGET_REFUSED`], and `None` for every other file. A successful binary reply that the
/// validator turns into `extract-budget` for that field is the host's refusal of the document.
/// Any other validator-produced budget failure is an error, so a valid fixture fails when a
/// host cap regresses. A budget error that the plugin sent is checked like any reply: the
/// validator keeps it only when its limit matches its budget.
fn decode(decoder: Decoder, value: Value, budget_field: Option<&str>) -> Result<(), String> {
    let text = "x".repeat(usize::try_from(longest_span(&value).min(1 << 16)).unwrap());
    let outcome: Result<(), PluginError> = match decoder {
        Decoder::HostBuilt => {
            panic!("{decoder:?} files are listed in a table and never decoded")
        }
        Decoder::InitializeResult => serde_json::from_value::<InitializeResult>(value)
            .map(drop)
            .map_err(|e| PluginError::OutputInvalid(e.to_string())),
        Decoder::PluginDeclaration => serde_json::from_value::<PluginDeclaration>(value)
            .map(drop)
            .map_err(|e| PluginError::OutputInvalid(e.to_string())),
        Decoder::TagResult => per_document(&value, &|e| parse_tags(e, &text).map(drop)),
        Decoder::ExtractResult => per_document(&value, &|e| parse_segments(e, &text).map(drop)),
        Decoder::ScoreResult => per_document(&value, &|e| parse_score(e).map(drop)),
        Decoder::FixResult => {
            // The sent findings are not in a result: give the fixer as many as the edits name,
            // each covering the whole document.
            let count = value
                .pointer("/results")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|e| e.get("edits").and_then(Value::as_array))
                .flatten()
                .filter_map(|e| e.get("finding").and_then(Value::as_u64))
                .max()
                .map_or(1, |m| m.min(64) + 1);
            let whole = Span {
                start: 0,
                end: text.len() as u64,
            };
            let findings: Vec<Finding> = (0..count)
                .map(|_| Finding {
                    rule: "core:x".into(),
                    severity: "warning".into(),
                    span: whole,
                    message: "m".into(),
                })
                .collect();
            per_document(&value, &|e| parse_edits(e, &text, &findings).map(drop))
        }
        Decoder::BinaryExtractResult => {
            // The adapter validates against the file length. The corpus gives none, so the
            // file is as long as its longest span.
            let length = longest_span(&value);
            let ids = sent_ids(&value, "document");
            per_document_entry(&value, &ids, &|entry| {
                binary_entry(entry, length, budget_field)
            })
        }
        Decoder::CompleteResult => {
            let ids = sent_ids(&value, "item");
            parse_completions(&value, &ids).map(drop)
        }
        Decoder::RecipeResult => parse_recipe(&value).map(drop),
        Decoder::RenderResult => parse_rendered(&value).map(drop),
    };
    outcome.map_err(|e| e.to_string())
}

/// The host's decode of one corpus file: the frame body through `strict::parse`, then the
/// check for the file's kind. The caller has already left out the files in the two tables.
fn host_decode(name: &str, bytes: &[u8], budget_field: Option<&str>) -> Result<(), String> {
    let value = strict::parse(bytes)?;
    if let Some(def) = def_of(name) {
        let decoder = lookup(DEFS, def).unwrap_or_else(|| panic!("{name}: no DEFS row for {def}"));
        return decode(decoder, value, budget_field);
    }
    match check_envelope(&value)? {
        // A well-formed error object is a valid reply.
        Envelope::Unsolicited
        | Envelope::Reply {
            reply: Err(PluginError::Rpc(_)),
            ..
        } => Ok(()),
        Envelope::Reply { reply: Err(e), .. } => Err(e.to_string()),
        Envelope::Reply {
            reply: Ok(result), ..
        } => {
            let decoder = RESPONSES
                .iter()
                .find(|(n, _)| *n == name)
                .unwrap_or_else(|| panic!("{name}: no RESPONSES row for this reply"))
                .1;
            decoder.map_or(Ok(()), |d| decode(d, result.value, budget_field))
        }
    }
}

/// Files whose diagnostic cannot contain the last field of the `cases.toml` pointer, with the
/// text that pins each one. The host's errors carry no JSON Pointer. Two shapes occur:
/// - `cases.toml` points at the parent object of a missing field, and the host names the
///   missing field.
/// - The host names the offending value or variant, not the field.
const PINNED: &[(&str, &str)] = &[
    // Missing field: the pointer is the parent object.
    ("CompleteResult--without-model.json", "`model`"),
    (
        "ExtractResult--segment-without-context.json",
        "missing field `context`",
    ),
    ("FixResult--edit-without-text.json", "missing field `text`"),
    (
        "FixResult--edit-without-finding.json",
        "missing field `finding`",
    ),
    (
        "FixResult--whole-document-edit-without-finding.json",
        "missing field `finding`",
    ),
    (
        "InitializeResult--hook-without-id.json",
        "missing field `id`",
    ),
    (
        "InitializeResult--requires-network-missing.json",
        "missing field `requiresNetwork`",
    ),
    (
        "PluginDeclaration--hook-without-id.json",
        "missing field `id`",
    ),
    ("RecipeResult--write-without-content.json", "has no content"),
    (
        "TagResult--result-without-document.json",
        "no string `document`",
    ),
    ("TagResult--span-end-missing.json", "missing field `end`"),
    // Binary extractor: the host rejects at the entry and says why, without naming the field.
    (
        "BinaryExtractResult--budget-as-outcome.json",
        "unknown variant `budget`",
    ),
    (
        "BinaryExtractResult--declined-without-reason.json",
        "reason for declining",
    ),
    (
        "BinaryExtractResult--error-with-segments.json",
        "holds an error and a result",
    ),
    (
        "BinaryExtractResult--error-with-unsupported.json",
        "holds an error and a result",
    ),
    (
        "BinaryExtractResult--outcome-and-error.json",
        "holds an error and a result",
    ),
    (
        "BinaryExtractResult--extracted-without-segments.json",
        "has no segments",
    ),
    (
        "BinaryExtractResult--media-type-too-long.json",
        "media type is longer",
    ),
    (
        "BinaryExtractResult--negative-span.json",
        "integer `-1`, expected u64",
    ),
    (
        "BinaryExtractResult--no-source-with-unsupported.json",
        "lists skipped content",
    ),
    (
        "BinaryExtractResult--segment-without-part.json",
        "missing field `part`",
    ),
    (
        "BinaryExtractResult--segment-without-role.json",
        "missing field `role`",
    ),
    (
        "BinaryExtractResult--unsupported-as-error.json",
        "extract-unsupported notice",
    ),
    (
        "BinaryExtractResult--unsupported-without-part.json",
        "missing field `part`",
    ),
    (
        "BinaryExtractResult--without-outcome.json",
        "missing field `outcome`",
    ),
    (
        "InitializeResult--binary-extractor-without-formats.json",
        "must list its formats",
    ),
    (
        "PluginDeclaration--binary-extractor-without-formats.json",
        "must list its formats",
    ),
    // The text names the value or variant, not the field.
    ("id-above-2-53.json", "integer 9007199254740992 outside"),
    (
        "error-code-below-range.json",
        "integer -9007199254740992 outside",
    ),
    (
        "FixResult--negative-finding.json",
        "integer `-1`, expected u64",
    ),
    (
        "RecipeResult--unknown-action.json",
        "unknown variant `chmod`",
    ),
    (
        "TagResult--negative-span.json",
        "integer `-1`, expected u64",
    ),
];

/// The text that the host's diagnostic must contain: a pinned text, else the last field name of
/// the pointer. An empty pointer means the root or any location, with no requirement.
fn needle(name: &str, pointer: &str) -> String {
    if let Some((_, text)) = PINNED.iter().find(|(n, _)| *n == name) {
        return (*text).to_owned();
    }
    pointer
        .rsplit('/')
        .find(|s| !s.is_empty() && s.parse::<u64>().is_err())
        .unwrap_or_default()
        .to_owned()
}

/// The last field of a `cases.toml` pointer, the one a budget failure must name.
fn field_of(pointer: &str) -> Option<&str> {
    pointer
        .rsplit('/')
        .find(|s| !s.is_empty() && s.parse::<u64>().is_err())
}

/// Whether `haystack` holds `needle` as a whole token: the characters around it are not letters,
/// digits or underscores. This stops `id` from matching inside `outside`.
fn contains_token(haystack: &str, needle: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    haystack.match_indices(needle).any(|(at, _)| {
        let before = haystack[..at].chars().next_back();
        let after = haystack[at + needle.len()..].chars().next();
        let left_ok = !(needle.chars().next().is_some_and(word) && before.is_some_and(word));
        let right_ok = !(needle.chars().next_back().is_some_and(word) && after.is_some_and(word));
        left_ok && right_ok
    })
}

/// Messages that the host sends to a plugin (plugin-protocol.md sections 3 and 5.1). The last
/// entry is the method of `request-unknown-method.json`, which shows a plugin an unknown request.
const HOST_TO_PLUGIN_METHODS: &[&str] = &[
    "initialize",
    "initialized",
    "shutdown",
    "exit",
    "$/cancelRequest",
    "tagger/tag",
    "extractor/extract",
    "binary-extractor/extract",
    "reporter/render",
    "fixer/fix",
    "scorer/score",
    "provider/complete",
    "recipe/plan",
    "future/thing",
];

/// Whether `name` with content `msg` may sit in [`HOST_BUILT`]: an instance of a host-built def,
/// or a request or notification whose method the host sends. A reply never qualifies.
fn eligible_host_built(name: &str, msg: &Value) -> bool {
    if let Some(def) = def_of(name) {
        return matches!(lookup(DEFS, def), Some(Decoder::HostBuilt));
    }
    msg.as_object().is_some_and(|o| {
        !o.contains_key("result")
            && !o.contains_key("error")
            && o.get("method")
                .and_then(Value::as_str)
                .is_some_and(|m| HOST_TO_PLUGIN_METHODS.contains(&m))
    })
}

/// Whether `name` may sit in [`SCHEMA_INVALID_HOST_IGNORES`].
fn eligible_ignored(name: &str) -> bool {
    name == "response-null-id-success.json"
}

#[rstest]
fn valid_file_is_accepted(
    #[files("../../schemas/v3/conformance/plugin-protocol/valid/*.json")] path: PathBuf,
) {
    let name = file_name(&path);
    if in_a_table(&dir_name(&path), &name) {
        return;
    }
    let bytes = fs::read(&path).expect("read case");
    if let Err(e) = host_decode(&name, &bytes, None) {
        panic!("{name} should be accepted: {e}");
    }
}

#[rstest]
fn invalid_file_is_rejected_at_its_location(
    #[files("../../schemas/v3/conformance/plugin-protocol/invalid/*.json")] path: PathBuf,
) {
    let name = file_name(&path);
    if in_a_table(&dir_name(&path), &name) {
        return;
    }
    let bytes = fs::read(&path).expect("read case");
    let pointer = cases()
        .get(&name)
        .and_then(toml::Value::as_str)
        .map_or_else(
            || panic!("{name} is missing from cases.toml"),
            str::to_owned,
        );
    let budget_field = listed(BUDGET_REFUSED, &dir_name(&path), &name)
        .then(|| field_of(&pointer))
        .flatten();
    let Err(diagnostic) = host_decode(&name, &bytes, budget_field) else {
        panic!("{name} should be rejected at `{pointer}`, but the host accepted it");
    };
    let field = needle(&name, &pointer);
    assert!(
        contains_token(&diagnostic, &field),
        "{name}: cases.toml says `{pointer}`; the host rejected it without naming `{field}`: {diagnostic}"
    );
}

#[rstest]
fn error_response_code_is_in_its_documented_range(
    #[files("../../schemas/v3/conformance/plugin-protocol/valid/error-response-*.json")]
    path: PathBuf,
) {
    let name = file_name(&path);
    let value = strict::parse(&fs::read(&path).expect("read case")).expect("strict parse");
    let error = value.get("error").expect("error object");
    let rpc = parse_error_object(error).unwrap_or_else(|e| panic!("{name}: {e}"));
    let documented = DOCUMENTED_CODES
        .iter()
        .find(|(c, _)| *c == rpc.code)
        .map_or("internal-error", |(_, n)| *n);
    // The reported code follows the number alone. A code outside the table, such as the plugin
    // range or any other number, is `internal-error` whatever `slopvac_code` says.
    assert_eq!(rpc.code_name(), documented, "{name}: code {}", rpc.code);
    assert_eq!(
        Some(rpc.plugin_code.as_str()),
        error.pointer("/data/slopvac_code").and_then(Value::as_str),
        "{name}"
    );
}

/// Every `(directory, file name)` pair in the corpus.
fn corpus_files() -> BTreeSet<(String, String)> {
    let mut files = BTreeSet::new();
    for dir in ["valid", "invalid"] {
        for entry in fs::read_dir(corpus().join(dir)).expect("corpus dir") {
            let name = entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned();
            if Path::new(&name)
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
            {
                files.insert((dir.to_owned(), name));
            }
        }
    }
    files
}

#[test]
fn every_def_prefix_in_the_corpus_has_a_host_decoder_row() {
    let missing: BTreeSet<String> = corpus_files()
        .iter()
        .filter_map(|(_, n)| def_of(n))
        .filter(|def| lookup(DEFS, def).is_none())
        .map(str::to_owned)
        .collect();
    assert!(missing.is_empty(), "add these to DEFS: {missing:?}");
}

#[test]
fn every_corpus_file_is_decoded_or_listed_in_exactly_one_table() {
    for (dir, name) in corpus_files() {
        let tables = TABLES.iter().filter(|t| listed(t, &dir, &name)).count();
        assert!(tables <= 1, "{dir}/{name} is in {tables} tables");
        // A budget-refused file is decoded, so it sits in no skip table.
        assert!(
            tables == 0 || !listed(BUDGET_REFUSED, &dir, &name),
            "{dir}/{name} is in BUDGET_REFUSED and a skip table"
        );
        // A file of a def that the host builds or cannot read yet has to be in its table.
        if let Some(decoder) = def_of(&name).and_then(|d| lookup(DEFS, d)) {
            match decoder {
                Decoder::HostBuilt => {
                    assert!(
                        listed(HOST_BUILT, &dir, &name),
                        "{dir}/{name}: add to HOST_BUILT"
                    );
                }
                _ => assert!(
                    !listed(HOST_BUILT, &dir, &name),
                    "{dir}/{name} has a decoder but sits in HOST_BUILT"
                ),
            }
        }
    }
}

#[test]
fn every_name_in_a_table_exists_once() {
    let files = corpus_files();
    for (label, table) in [
        ("HOST_BUILT", HOST_BUILT),
        ("SCHEMA_INVALID_HOST_IGNORES", SCHEMA_INVALID_HOST_IGNORES),
        ("BUDGET_REFUSED", BUDGET_REFUSED),
    ] {
        let mut seen = BTreeSet::new();
        for (dir, name) in table {
            let key = ((*dir).to_owned(), (*name).to_owned());
            assert!(files.contains(&key), "{label}: {dir}/{name} does not exist");
            assert!(seen.insert(key), "{label}: {dir}/{name} is listed twice");
        }
    }
}

#[test]
fn every_table_entry_belongs_to_its_table() {
    for (dir, name) in HOST_BUILT {
        let bytes = fs::read(corpus().join(dir).join(name)).expect("read case");
        let msg = strict::parse(&bytes).unwrap_or(Value::Null);
        assert!(
            eligible_host_built(name, &msg),
            "{dir}/{name} is not host-built"
        );
    }
    for (dir, name) in SCHEMA_INVALID_HOST_IGNORES {
        assert!(eligible_ignored(name), "{dir}/{name} is not allowed here");
    }
}

#[test]
fn a_reply_in_host_built_fails_the_check() {
    let reply = serde_json::json!({"jsonrpc": "2.0", "id": 1, "result": null});
    assert!(!eligible_host_built("response-initialize.json", &reply));
    assert!(!eligible_host_built("TagResult--x.json", &reply));
    let request = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "shutdown"});
    assert!(eligible_host_built("request-shutdown.json", &request));
}

#[test]
fn another_file_in_the_ignored_table_fails_the_check() {
    assert!(!eligible_ignored("response-initialize.json"));
    assert!(eligible_ignored("response-null-id-success.json"));
}

#[test]
fn a_field_name_matches_only_as_a_whole_token() {
    assert!(!contains_token("integer 9 outside range", "id"));
    assert!(contains_token("missing field `id`", "id"));
}

#[test]
fn cases_toml_names_exactly_the_invalid_files() {
    let on_disk: BTreeSet<String> = corpus_files()
        .into_iter()
        .filter(|(d, _)| d == "invalid")
        .map(|(_, n)| n)
        .collect();
    let listed: BTreeSet<String> = cases().keys().cloned().collect();
    assert_eq!(on_disk, listed);
}

#[test]
fn host_drops_a_null_id_reply() {
    // The schema refuses a success reply with a null id. The host's reader counts any reply with
    // a null id as unsolicited and drops it (plugin-protocol.md section 6.1).
    let bytes = fs::read(corpus().join("invalid/response-null-id-success.json")).expect("read");
    let value = strict::parse(&bytes).expect("strict parse");
    assert!(matches!(check_envelope(&value), Ok(Envelope::Unsolicited)));
}
