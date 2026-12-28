//! The JSON that `slopvac claims` and `slopvac review` print, pinned byte for byte as insta
//! binary snapshots (a text snapshot would trim trailing whitespace and normalize CRLF).
//!
//! The snapshots under `tests/it/snapshots` with the `wire_` prefix are the published wire
//! format. A change that alters one is a contract change. Review the diff with
//! `cargo insta review`, and never accept one to make a failing test pass. The binary's own
//! stdout is pinned against the same files in the `slopvac` crate (`tests/agents_wire.rs`); the
//! provider-backed plan stays here.

use std::fs;
use std::path::{Path, PathBuf};

use slopvac_agents::claims;
use slopvac_agents::error::AgentsError;
use slopvac_agents::review::{
    self, ModelProvider, ProviderReply, ProviderRequest, ReplyItem, ReviewEnv,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const ORIGINAL: &str = include_str!("../fixtures/claims/original.md");
const REVISED: &str = include_str!("../fixtures/claims/revised.md");

/// A provider that declares one model and reports another for the first two payload items.
struct Reporting;

impl ModelProvider for Reporting {
    fn name(&self) -> &'static str {
        "reporting"
    }
    fn model(&self) -> Option<&str> {
        Some("claude-x")
    }
    fn review(&self, request: &ProviderRequest<'_>) -> Result<ProviderReply, AgentsError> {
        Ok(ProviderReply::new(
            request
                .items
                .iter()
                .enumerate()
                .map(|(i, sent)| {
                    let model = if sent.item < 2 {
                        "gpt-5"
                    } else {
                        request.model
                    };
                    ReplyItem::text(i, "reported", model)
                })
                .collect(),
        ))
    }
}

/// Pins the bytes of `actual` as the binary snapshot `name`, in the directory that the `slopvac` crate also reads,
/// under the bare name so that both crates compare against one file.
fn assert_wire(name: &str, actual: &str) {
    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_path(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/it/snapshots"));
    settings.set_prepend_module_to_snapshot(false);
    settings.bind(|| {
        insta::assert_binary_snapshot!(name, actual.as_bytes().to_vec());
    });
}

fn files(dir: &Path) -> Result<(PathBuf, PathBuf), Box<dyn std::error::Error>> {
    let (old, new) = (dir.join("old.md"), dir.join("new.md"));
    fs::write(&old, ORIGINAL)?;
    fs::write(&new, REVISED)?;
    Ok((old, new))
}

fn claims_json() -> Result<String, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let (old, new) = files(dir.path())?;
    let matches = claims::command().try_get_matches_from([
        "claims".to_owned(),
        new.display().to_string(),
        "--original".to_owned(),
        old.display().to_string(),
    ])?;
    Ok(claims::run(&matches)?)
}

fn plan_json(extra: &[&str], env: &ReviewEnv<'_>) -> Result<String, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let (old, new) = files(dir.path())?;
    let mut argv = vec![
        "review".to_owned(),
        new.display().to_string(),
        "--original".to_owned(),
        old.display().to_string(),
    ];
    argv.extend(extra.iter().map(|s| (*s).to_owned()));
    let matches = review::command().try_get_matches_from(argv)?;
    Ok(review::run(&matches, env)?)
}

#[test]
fn claims_report_bytes_are_stable() -> TestResult {
    assert_wire("wire_claims.json", &claims_json()?);
    Ok(())
}

#[test]
fn dry_run_plan_bytes_are_stable() -> TestResult {
    let plan = plan_json(
        &[
            "--dry-run",
            "--author-model",
            "gpt-5",
            "--reviewer-model",
            "gpt-5",
        ],
        &ReviewEnv::default(),
    )?;
    assert_wire("wire_plan_dry_run.json", &plan);
    Ok(())
}

#[test]
fn plan_with_a_reported_model_keeps_its_item_locations_byte_for_byte() -> TestResult {
    let env = ReviewEnv {
        provider: Some(&Reporting),
        ..ReviewEnv::default()
    };
    let plan = plan_json(
        &["--author-model", "gpt-5", "--reviewer-model", "claude-x"],
        &env,
    )?;
    assert_wire("wire_plan_reported.json", &plan);
    Ok(())
}
