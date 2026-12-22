//! The protocol acceptance corpus (bead slopvac-8l4.9.216.2).
//!
//! Every case in `tests/fixtures/protocol-acceptance/` is one file of raw bytes, `<name>.bin`,
//! and a sidecar `<name>.json` that says what a conforming reader does with it and quotes the
//! sentence of `docs/contract/plugin-protocol.md` the case comes from. The cases are derived
//! from the contract text and the schema, not from the code. `tests/fixtures/protocol-acceptance-map.md`
//! maps contract sentence to case.
//!
//! # Sidecar
//!
//! - `kind`: `frame` (a byte stream read frame by frame), `message` (one frame body: strict
//!   JSON, then the JSON-RPC envelope), `reply:<hook-kind>` (the `result` of a response to that
//!   hook's request, read through the typed validators), `reply:error` (an error object),
//!   `reply:initialize` (an `InitializeResult` the host takes through its handshake, `check_reply` included), `declaration` (a manifest `PluginDeclaration`)
//!   or `path:document` / `path:resolve` (the path rules of section 8).
//! - `expect`: `accept` or `refuse`. `refuse` names the `code` the contract gives. `accept` may
//!   name a `value`, the detail the reader reports (see [`Outcome`]). The contract and the host
//!   agree on every case: a case where they differ is settled in the host or in the contract
//!   text before it lands, so `the_corpus_is_well_formed` refuses any other `expect`,
//!   `host-disagrees` included.
//! - `contract`: the quoted contract sentence or section.
//! - Optional inputs: `limit` (the body limit of a `frame` case), `append_spaces` (pads the file
//!   so a large body needs no large fixture), and `request` (`text`, `findings`, `documents`,
//!   `items`, `byte_length`, `root`, `stdin`) for the cases that need the request they answer.
//!
//! # Two readers
//!
//! A reader implements [`ProtocolReader`]: one `read` per case, bytes in, [`Outcome`] out. Every
//! case runs through the host ([`HostReader`]) and, where the core owns the rules, through the
//! `slopvac-plugin` core alone ([`CoreReader`]). A case fails when either reader leaves its
//! `expect` and `code`. The code is an umbrella, so `protocol_host_text.rs` also pins the host's
//! outcome and text for every host-read case against one snapshot recorded from the merge-base
//! host. The host reader and the corpus loader live in `acceptance/mod.rs`, which both tests
//! share. `SHARED_KINDS` go through both readers, `CORE_ONLY_KINDS` through the core, and
//! `HOST_ONLY_KINDS` through the host until bead `slopvac-8l4.9.216.19` moves their validators
//! to the core. A kind in none of the lists fails
//! `the_corpus_is_well_formed`, so no case drops out of either run.
#![cfg(unix)]

#[expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::BufReader;
use std::path::Path;

use serde_json::Value;

mod acceptance;

use acceptance::{
    Case, DEFAULT_LIMIT, HostReader, OUTPUT_INVALID, Outcome, ProtocolReader, VIOLATION,
    corpus_dir, describe_body, load, readers_of, take_notes,
};

/// The `slopvac-plugin` core alone: its codec, strict reader, envelope check, error object,
/// code table and in-flight table, with no host type in the way.
struct CoreReader;

impl ProtocolReader for CoreReader {
    #[expect(clippy::panic, reason = "test code: a panic is a failed test")]
    fn read(&mut self, case: &Case) -> Outcome {
        match case.kind() {
            "frame" => core_frames(case),
            "message" => match slopvac_plugin::parse_strict(&case.bytes).map(|v| {
                slopvac_plugin::read_envelope(&v, &slopvac_plugin::Overflow::default()).map(drop)
            }) {
                Ok(Ok(())) => Outcome::Accept(None),
                Ok(Err(_)) | Err(_) => Outcome::Refuse(VIOLATION.into()),
            },
            "reply:error" => {
                let Ok(v) = slopvac_plugin::parse_strict(&case.bytes) else {
                    return Outcome::Refuse(VIOLATION.into());
                };
                match slopvac_plugin::parse_error_object(&v) {
                    Ok(e) => {
                        Outcome::Accept(Some(slopvac_plugin::rpc_code_name(e.code).to_owned()))
                    }
                    Err(_) => Outcome::Refuse(OUTPUT_INVALID.into()),
                }
            }
            "requests" => core_requests(case),
            other => panic!("the core reads no {other} case"),
        }
    }
}

#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
fn core_frames(case: &Case) -> Outcome {
    let limit = case.meta["limit"]
        .as_u64()
        .map_or(DEFAULT_LIMIT, |l| usize::try_from(l).expect("limit"));
    let mut r = BufReader::new(&case.bytes[..]);
    let mut bodies = Vec::new();
    loop {
        match slopvac_plugin::read_frame(&mut r, limit) {
            Ok(Some(body)) => bodies.push(describe_body(&body)),
            Ok(None) => {
                return Outcome::Accept(Some(format!(
                    "frames={} bodies={}",
                    bodies.len(),
                    bodies.join(",")
                )));
            }
            Err(slopvac_plugin::FrameError::Framing(_)) => {
                return Outcome::Refuse(VIOLATION.into());
            }
            Err(e) => panic!("{e}"),
        }
    }
}

/// The plugin side of section 6: the host's frames read through the core's in-flight table under
/// the case's `maxInFlight`, with handlers that never return. A host fault is a refusal, and it
/// must be the over-`maxInFlight` fault; otherwise the value lists the ids a cancel answered at
/// once, `cancelled=<id>,...`, then the ids refused with `invalid-request`, ` invalid=<id>,...`,
/// and then the ids whose cancel was deferred, ` deferred=<id>,...`, each when there are any.
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
fn core_requests(case: &Case) -> Outcome {
    let max = usize::try_from(case.meta["max_in_flight"].as_u64().expect("max_in_flight"))
        .expect("max_in_flight");
    let mut table = slopvac_plugin::InFlight::new(max);
    let mut cancelled = Vec::new();
    let mut invalid = Vec::new();
    let mut deferred = Vec::new();
    let mut running = Vec::new();
    let mut r = BufReader::new(&case.bytes[..]);
    loop {
        let body = match slopvac_plugin::read_frame(&mut r, DEFAULT_LIMIT) {
            Ok(Some(body)) => body,
            Ok(None) => {
                let mut value = format!("cancelled={}", cancelled.join(","));
                if !invalid.is_empty() {
                    value = format!("{value} invalid={}", invalid.join(","));
                }
                if !deferred.is_empty() {
                    value = format!("{value} deferred={}", deferred.join(","));
                }
                return Outcome::Accept(Some(value));
            }
            Err(slopvac_plugin::FrameError::Framing(_)) => {
                return Outcome::Refuse(VIOLATION.into());
            }
            Err(e) => panic!("{e}"),
        };
        let msg = slopvac_plugin::parse_strict(&body).expect("a host message");
        let method = msg["method"]
            .as_str()
            .expect("a host request or notification");
        if method == "$/cancelRequest" {
            let id = msg["params"]["id"].as_u64().expect("cancelled id");
            match table.cancel(id) {
                slopvac_plugin::Cancel::Answered(answer) => cancelled.push(answer.id.to_string()),
                slopvac_plugin::Cancel::Deferred => deferred.push(id.to_string()),
                slopvac_plugin::Cancel::Unknown => {}
                other => panic!("{other:?}"),
            }
        } else if let Some(id) = msg["id"].as_u64() {
            match table.admit(id) {
                Ok(ticket) => running.push(ticket),
                Err(slopvac_plugin::Refusal::IdPending { id }) => invalid.push(id.to_string()),
                Err(slopvac_plugin::Refusal::Fault(fault)) => {
                    assert_eq!(fault, slopvac_plugin::HostFault::OverMaxInFlight { max });
                    return Outcome::Refuse(VIOLATION.into());
                }
                Err(e) => panic!("{e}"),
            }
        }
    }
}

#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn spec_matches(outcome: &Outcome, spec: &Value) -> bool {
    match (spec["expect"].as_str().expect("expect"), outcome) {
        ("accept", Outcome::Accept(got)) => spec["value"]
            .as_str()
            .is_none_or(|want| got.as_deref() == Some(want)),
        ("refuse", Outcome::Refuse(code)) => spec["code"].as_str() == Some(code),
        _ => false,
    }
}

/// Run every case of `areas` through the readers its kind names.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn run_areas(areas: &[&str]) {
    let mut host = HostReader::default();
    let mut core = CoreReader;
    let mut failures = Vec::new();
    for area in areas {
        let cases = load(area);
        assert!(!cases.is_empty(), "no cases in area {area}");
        let mut slowest = (std::time::Duration::ZERO, String::new());
        let started = std::time::Instant::now();
        for case in &cases {
            let t = std::time::Instant::now();
            let (on_host, on_core) = readers_of(case.kind()).expect("a listed kind");
            let spec = &case.meta;
            let mut check = |side: &str, reader: &mut dyn ProtocolReader| {
                let got = reader.read(case);
                if !spec_matches(&got, spec) {
                    failures.push(format!(
                        "{area}/{} ({side}): got {got:?}, want {spec}",
                        case.name
                    ));
                }
                got
            };
            if on_host {
                if host.replay.is_none() && case.kind().starts_with("reply:") {
                    host.prepare();
                }
                check("host", &mut host);
                // The host's text is compared in `protocol_host_text.rs`; drop it here.
                take_notes();
            }
            if on_core {
                check("core", &mut core);
            }
            slowest = slowest.max((t.elapsed(), case.name.clone()));
        }
        // Timing is reported, never asserted: set PROTOCOL_ACCEPTANCE_TIMING=1 and run with --no-capture.
        if std::env::var_os("PROTOCOL_ACCEPTANCE_TIMING").is_some() {
            #[expect(clippy::print_stderr, reason = "opt-in timing report")]
            {
                eprintln!(
                    "timing {area}: {} cases, {:?} in all, slowest {} at {:?}",
                    cases.len(),
                    started.elapsed(),
                    slowest.1,
                    slowest.0
                );
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The areas that read bytes in this process, one test each.
macro_rules! local_areas {
    ($($test:ident => $area:literal),* $(,)?) => {
        $(#[test] fn $test() { run_areas(&[$area]); })*
    };
}

local_areas! {
    framing => "framing",
    size_cap => "size-cap",
    strict_json => "strict-json",
    envelope => "envelope",
    errors => "errors",
    in_flight => "in-flight",
}

/// The areas that run hook replies through the replay plugin share one plugin process, so its
/// start-up is paid once.
const REPLY_AREAS: &[&str] = &[
    "absent-null",
    "binary-shapes",
    "fixer-envelope",
    "id-echo",
    "ignored-fields",
    "paths",
    "score-range",
    "shapes",
    "spans",
];

#[test]
fn hook_replies() {
    run_areas(REPLY_AREAS);
}

const LOCAL_AREAS: &[&str] = &[
    "framing",
    "size-cap",
    "strict-json",
    "envelope",
    "errors",
    "in-flight",
];

/// Every file belongs to a case with both halves, every case to a known area, and every case
/// names a contract sentence and a valid expectation.
#[test]
fn the_corpus_is_well_formed() {
    let mut halves: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for e in fs::read_dir(corpus_dir()).expect("dir") {
        let p = e.expect("entry").path();
        let stem = p.file_stem().expect("stem").to_string_lossy().into_owned();
        let slot = halves.entry(stem).or_default();
        match p.extension().and_then(|e| e.to_str()) {
            Some("bin") => slot.0 = true,
            Some("json") => slot.1 = true,
            other => panic!("stray file {p:?} ({other:?})"),
        }
    }
    let mut problems = Vec::new();
    for (stem, (bin, json)) in &halves {
        if !(*bin && *json) {
            problems.push(format!("{stem}: needs both a .bin and a .json"));
            continue;
        }
        let meta: Value = serde_json::from_slice(
            &fs::read(corpus_dir().join(format!("{stem}.json"))).expect("sidecar"),
        )
        .expect("json");
        let area = meta["area"].as_str().unwrap_or_default();
        if !(LOCAL_AREAS.contains(&area) || REPLY_AREAS.contains(&area)) {
            problems.push(format!("{stem}: unknown area {area:?}"));
        }
        if meta["contract"].as_str().is_none_or(str::is_empty) {
            problems.push(format!("{stem}: no contract sentence"));
        }
        let kind = meta["kind"].as_str().unwrap_or_default();
        if readers_of(kind).is_none() {
            problems.push(format!(
                "{stem}: kind {kind:?} is in none of SHARED_KINDS, CORE_ONLY_KINDS and HOST_ONLY_KINDS"
            ));
        }
        let shape_ok = |s: &Value| match s["expect"].as_str() {
            Some("accept") => true,
            Some("refuse") => s["code"].is_string(),
            _ => false,
        };
        if meta["expect"] == "host-disagrees" {
            problems.push(format!(
                "{stem}: host-disagrees: settle it in the host or the contract text"
            ));
        } else if !shape_ok(&meta) {
            problems.push(format!("{stem}: bad expectation"));
        }
    }
    problems.extend(map_mismatches(&halves.keys().cloned().collect()));
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Compare the case stems on disk with the stems the map lists, so a deleted or an unmapped case
/// shows as a problem. A stem is a backticked token in the last cell of a map table row.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn map_mismatches(on_disk: &BTreeSet<String>) -> Vec<String> {
    let map = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/protocol-acceptance-map.md"),
    )
    .expect("map");
    let mut mapped = BTreeSet::new();
    let mut in_cases = false;
    for line in map.lines() {
        if line.starts_with("## ") {
            in_cases =
                !line.starts_with("## Settled disagreements") && !line.starts_with("## Reading");
        }
        if !in_cases || !line.starts_with('|') {
            continue;
        }
        let cell = line.rsplit_once("| ").map_or("", |(_, last)| last);
        let cell = cell.trim_end_matches(" |").trim_end_matches('|');
        mapped.extend(cell.split('`').skip(1).step_by(2).map(str::to_owned));
    }
    let missing = on_disk
        .difference(&mapped)
        .map(|s| format!("{s}: not in the map"));
    let stale = mapped
        .difference(on_disk)
        .map(|s| format!("{s}: in the map, no case"));
    missing.chain(stale).collect()
}
