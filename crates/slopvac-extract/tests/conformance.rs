//! Replays the binary extraction conformance vectors and checks the crate's ids and codes
//! against the generated schema and code table. Every expected value comes from the files.

#![allow(
    clippy::panic,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]

use std::path::PathBuf;

use serde_json::Value;
use slopvac_extract::{
    BinaryFormat, BudgetName, ByteSpan, DeclineReason, Disposition, Extraction, Extractor, Failure,
    ReadOutcome, Reply, Segment, Unsupported, ValidationError, escaped_len, validate,
};

fn repo_file(path: &str) -> Value {
    let full = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path);
    let text = std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{}: {e}", full.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", full.display()))
}

fn vectors(name: &str) -> Value {
    repo_file(&format!("schemas/v3/conformance/plugin-protocol/{name}"))
}

fn u64_of(v: &Value) -> u64 {
    v.as_u64().unwrap_or_else(|| panic!("not a count: {v}"))
}

fn usize_of(v: &Value) -> usize {
    usize::try_from(u64_of(v)).expect("fits usize")
}

fn str_of(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not a string: {v}"))
}

fn array_of(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap_or_else(|| panic!("not an array: {v}"))
}

/// A distinct locator of exactly `chars` ASCII characters for each index.
fn locator(index: usize, chars: usize) -> String {
    let digits = index.to_string();
    assert!(digits.len() <= chars, "locator too short for {index}");
    format!("{digits:0>chars$}")
}

/// Assert that `result` matches an `expected` entry: `"accepted"` or an `extract-budget`
/// object with `budget` and `limit`.
fn assert_expected(id: &str, expected: &Value, result: Result<(), ValidationError>) {
    if expected == "accepted" {
        assert_eq!(result, Ok(()), "{id}");
        return;
    }
    let error = result.expect_err(id);
    assert_eq!(error.code(), str_of(&expected["code"]), "{id}");
    let ValidationError::Budget { budget, limit } = error else {
        panic!("{id}: not a budget breach");
    };
    assert_eq!(budget.as_str(), str_of(&expected["budget"]), "{id}");
    assert_eq!(limit, u64_of(&expected["limit"]), "{id}");
    let failure = Failure::Budget { budget, limit };
    assert_eq!(
        failure.rpc_code(),
        expected["error"].as_i64().expect("number"),
        "{id}"
    );
}

fn validate_segments(segments: Vec<Segment>) -> Result<(), ValidationError> {
    let reply = Reply::Read(Extraction::new(ReadOutcome::Extracted, segments, vec![]));
    validate(u64::MAX, reply, Extractor::Plugin).map(|_| ())
}

#[test]
fn binary_caps_budgets_match_the_crate() {
    let file = vectors("binary-caps.json");
    let budgets = file["budgets"].as_object().expect("object");
    assert_eq!(budgets.len(), BudgetName::LISTED.len());
    for (name, limit) in budgets {
        let budget = BudgetName::parse(name);
        assert!(BudgetName::LISTED.contains(&budget), "{name}");
        assert_eq!(budget.limits().first(), Some(&u64_of(limit)), "{name}");
    }
}

#[test]
fn nightly_binary_caps_cases_replay_through_the_validator() {
    let file = vectors("binary-caps.json");
    for case in array_of(&file["cases"]) {
        let id = str_of(&case["id"]);
        let count = usize_of(&case["segments"]);
        let text = "x".repeat(usize_of(&case["text_bytes_each"]));
        let part = "p".repeat(usize_of(&case["part_chars"]));
        let locator_chars = usize_of(&case["locator_chars"]);
        let segments = (0..count)
            .map(|i| {
                Segment::new(
                    part.clone(),
                    locator(i, locator_chars),
                    ByteSpan::new(0, 0),
                    text.clone(),
                    "prose",
                    "body",
                )
            })
            .collect();
        assert_expected(id, &case["expected"], validate_segments(segments));
    }
}

#[test]
fn binary_locator_escape_cases_replay_through_the_validator() {
    let file = vectors("binary-locator-escape.json");
    for case in array_of(&file["cases"]) {
        let id = str_of(&case["id"]);
        let sent: String = array_of(&case["parts"])
            .iter()
            .flat_map(|pair| {
                let c = str_of(&pair[0]);
                std::iter::repeat_n(c, usize_of(&pair[1]))
            })
            .collect();
        assert_eq!(sent.chars().count(), usize_of(&case["sent_chars"]), "{id}");
        assert_eq!(escaped_len(&sent), usize_of(&case["escaped_chars"]), "{id}");
        let segment = Segment::new("part", sent, ByteSpan::new(0, 0), "t", "prose", "body");
        assert_expected(id, &case["expected"], validate_segments(vec![segment]));
    }
}

#[test]
fn binary_outcomes_validator_cases_map_the_extractor_to_its_code() {
    let file = vectors("binary-outcomes.json");
    for case in array_of(&file["validator_cases"]) {
        let extractor = match str_of(&case["source"]) {
            "built-in" => Extractor::BuiltIn,
            "plugin" => Extractor::Plugin,
            other => panic!("unknown source {other}"),
        };
        let reply = Reply::Read(Extraction::new(ReadOutcome::Extracted, vec![], vec![]));
        let error = validate(1, reply, extractor).expect_err("no segments");
        assert_eq!(error.code(), str_of(&case["code"]));
        assert_eq!(
            i64::from(error.disposition().exit_code()),
            case["exit"].as_i64().expect("exit")
        );
    }
}

fn wire_segment(v: &Value) -> Segment {
    Segment::new(
        str_of(&v["part"]),
        str_of(&v["locator"]),
        ByteSpan::new(u64_of(&v["span"]["start"]), u64_of(&v["span"]["end"])),
        str_of(&v["text"]),
        str_of(&v["context"]),
        str_of(&v["role"]),
    )
}

fn wire_unsupported(v: &Value) -> Unsupported {
    let mut entry = Unsupported::new(str_of(&v["part"]));
    if let Some(locator) = v.get("locator") {
        entry = entry.with_locator(str_of(locator));
    }
    if let Some(media_type) = v.get("media_type") {
        entry = entry.with_media_type(str_of(media_type));
    }
    entry
}

fn wire_reply(result: &Value) -> Reply {
    if let Some(error) = result.get("error") {
        let data = &error["data"];
        let failure = match str_of(&data["slopvac_code"]) {
            "binary-input-declined" => Failure::Declined(
                DeclineReason::from_wire(str_of(&data["reason"])).expect("listed reason"),
            ),
            "binary-encrypted" => Failure::Encrypted,
            "extract-malformed" => Failure::Malformed,
            "extract-budget" => Failure::Budget {
                budget: BudgetName::parse(str_of(&data["budget"])),
                limit: u64_of(&data["limit"]),
            },
            other => panic!("unknown code {other}"),
        };
        assert_eq!(failure.rpc_code(), error["code"].as_i64().expect("number"));
        return Reply::Failed(failure);
    }
    let outcome = match str_of(&result["outcome"]) {
        "extracted" => ReadOutcome::Extracted,
        "empty" => ReadOutcome::Empty,
        "no-source" => ReadOutcome::NoSource,
        other => panic!("unknown outcome {other}"),
    };
    let list = |key: &str| result.get(key).map(array_of).cloned().unwrap_or_default();
    Reply::Read(Extraction::new(
        outcome,
        list("segments").iter().map(wire_segment).collect(),
        list("unsupported").iter().map(wire_unsupported).collect(),
    ))
}

#[test]
fn binary_outcomes_cases_give_their_report_and_exit() {
    let file = vectors("binary-outcomes.json");
    for case in array_of(&file["cases"]) {
        let id = str_of(&case["id"]);
        let outcome = validate(u64::MAX, wire_reply(&case["result"]), Extractor::Plugin)
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        let path = str_of(&case["path"]);
        let document = outcome.disposition(path);
        let mut notices: Vec<(&str, &str)> = Vec::new();
        let mut unchecked: Vec<&str> = Vec::new();
        let mut record = |d: Disposition| match d {
            Disposition::Complete => {}
            Disposition::InfoNotice(code) => notices.push((code, "info")),
            Disposition::Incomplete(code) => unchecked.push(code),
            _ => panic!("{id}: new disposition"),
        };
        record(document);
        if let slopvac_extract::Outcome::Read(validated) = &outcome {
            validated
                .unsupported()
                .iter()
                .for_each(|entry| record(entry.disposition()));
        }
        let expected_notices: Vec<(&str, &str)> = array_of(&case["notices"])
            .iter()
            .map(|n| (str_of(&n["code"]), str_of(&n["level"])))
            .collect();
        let expected_unchecked: Vec<&str> =
            array_of(&case["unchecked"]).iter().map(str_of).collect();
        assert_eq!(notices, expected_notices, "{id}");
        assert_eq!(unchecked, expected_unchecked, "{id}");
        let exit = if unchecked.is_empty() { 0 } else { 2 };
        assert_eq!(exit, document.exit_code(), "{id}");
        assert_eq!(
            i64::from(exit),
            case["exit"].as_i64().expect("exit"),
            "{id}"
        );
    }
}

fn schema_enum(def: &str) -> Vec<String> {
    let schema = repo_file("schemas/v3/plugin-protocol.schema.json");
    array_of(&schema["$defs"][def]["enum"])
        .iter()
        .map(|v| str_of(v).to_owned())
        .collect()
}

#[test]
fn format_ids_match_the_protocol_schema() {
    let ids: Vec<_> = BinaryFormat::ALL
        .iter()
        .map(|f| f.as_str().to_owned())
        .collect();
    assert_eq!(ids, schema_enum("BinaryFormat"));
    for id in &ids {
        assert_eq!(
            BinaryFormat::from_id(id).map(BinaryFormat::as_str),
            Some(id.as_str())
        );
    }
}

#[test]
fn budget_names_match_the_protocol_schema() {
    let names: Vec<_> = BudgetName::LISTED
        .iter()
        .map(|b| b.as_str().to_owned())
        .collect();
    assert_eq!(names, schema_enum("BinaryBudget"));
}

#[test]
fn decline_reasons_match_the_protocol_schema() {
    let reasons: Vec<_> = DeclineReason::ALL
        .iter()
        .map(|r| r.as_str().to_owned())
        .collect();
    assert_eq!(reasons, schema_enum("BinaryDeclineReason"));
}

#[test]
fn every_code_is_in_the_protocol_code_table() {
    let table = repo_file("docs/reference/plugin-protocol-codes.json");
    let rpc = |code: &str| {
        array_of(&table["rpc"])
            .iter()
            .find(|row| row["slopvac_code"] == code)
            .and_then(|row| row["code"].as_i64())
    };
    let host = |code: &str| {
        array_of(&table["host"])
            .iter()
            .any(|row| row["slopvac_code"] == code)
    };
    let failures = [
        Failure::Declined(DeclineReason::UnknownFormat),
        Failure::Encrypted,
        Failure::Malformed,
        Failure::Budget {
            budget: BudgetName::Text,
            limit: 1,
        },
    ];
    for failure in &failures {
        assert_eq!(
            rpc(failure.code()),
            Some(failure.rpc_code()),
            "{}",
            failure.code()
        );
    }
    for detection in [
        slopvac_extract::Detection::NoSource,
        slopvac_extract::Detection::Encrypted,
        slopvac_extract::Detection::Mismatch,
        slopvac_extract::Detection::Unsupported(slopvac_extract::UnsupportedFormat::Pdf),
    ] {
        let code = detection
            .disposition()
            .and_then(Disposition::code)
            .expect("a code");
        assert!(host(code) || rpc(code).is_some(), "{code}");
    }
    for extractor in [Extractor::BuiltIn, Extractor::Plugin] {
        let reply = Reply::Read(Extraction::new(ReadOutcome::Extracted, vec![], vec![]));
        let code = validate(1, reply, extractor).expect_err("invalid").code();
        assert!(host(code), "{code}");
    }
    assert!(host(
        Unsupported::new("a").disposition().code().expect("code")
    ));
}
