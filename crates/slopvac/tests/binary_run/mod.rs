//! The harness that runs the built `slopvac lint` binary on files in a temporary directory,
//! and the builders of the ZIP and PNG containers the binary tests read.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]
#![allow(
    dead_code,
    reason = "each test binary that declares `mod binary_run;` uses a subset"
)]

use std::fs;
use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use snapbox::cmd::{Command, cargo_bin};
use zip::CompressionMethod;
use zip::write::{SimpleFileOptions, ZipWriter};

/// The rule that fires on `leverage` with the default config.
pub(crate) const RULE: &str = "core:prose-inflation.slop-lexicon";

/// The result of one `slopvac lint --format json` run.
pub(crate) struct Run {
    pub(crate) code: Option<i32>,
    pub(crate) report: Value,
    pub(crate) stderr: String,
}

impl Run {
    /// The report paths of the documents, in report order.
    pub(crate) fn paths(&self) -> Vec<&str> {
        self.report["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .map(|d| d["path"].as_str().expect("document path"))
            .collect()
    }

    /// The document at `path`.
    pub(crate) fn document(&self, path: &str) -> &Value {
        self.report["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .find(|d| d["path"] == path)
            .unwrap_or_else(|| panic!("no document {path}: {}", self.report))
    }

    /// The codes of the root notices.
    pub(crate) fn notice_codes(&self) -> Vec<&str> {
        self.report["notices"]
            .as_array()
            .expect("notices")
            .iter()
            .map(|n| n["code"].as_str().expect("notice code"))
            .collect()
    }
}

pub(crate) fn command(dir: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
        "GITHUB_ACTIONS",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", dir)
        .env("XDG_CACHE_HOME", dir.join(".cache"))
        .env("XDG_DATA_HOME", dir.join(".data"))
        .env("XDG_STATE_HOME", dir.join(".state"))
        .env("XDG_CONFIG_HOME", dir.join(".config"))
        .current_dir(dir)
        .timeout(Duration::from_secs(60))
}

/// Write `files` into a fresh directory and run `slopvac lint --format json <args>` there.
/// The report must match the published schema.
pub(crate) fn lint(files: &[(&str, &[u8])], args: &[&str]) -> Run {
    let dir = tempfile::tempdir().expect("temp dir");
    for (name, bytes) in files {
        fs::write(dir.path().join(name), bytes).expect("write fixture");
    }
    lint_in(dir.path(), args)
}

/// Run `slopvac lint --format json <args>` in `dir`. The report must match the published
/// schema.
pub(crate) fn lint_in(dir: &Path, args: &[&str]) -> Run {
    let output = command(dir)
        .args(["lint", "--format", "json"])
        .args(args)
        .output()
        .expect("slopvac runs");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    let report: Value = serde_json::from_str(&stdout).expect("a JSON report");
    assert_valid(&report);
    Run {
        code: output.status.code(),
        report,
        stderr: String::from_utf8(output.stderr).expect("UTF-8 stderr"),
    }
}

pub(crate) fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).expect("schema file")).expect("schema JSON")
}

/// The report validates against `lint-report.schema.json`.
pub(crate) fn assert_valid(report: &Value) {
    let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3");
    let common = read_json(&schemas.join("common.schema.json"));
    let id = common["$id"].as_str().expect("schema id").to_owned();
    let registry = jsonschema::Registry::new()
        .add(id, common)
        .expect("register common")
        .prepare()
        .expect("prepare registry");
    let validator = jsonschema::options()
        .with_registry(&registry)
        .build(&read_json(&schemas.join("lint-report.schema.json")))
        .expect("schema compiles");
    let errors: Vec<String> = validator
        .iter_errors(report)
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:?}\n{report}");
}

/// A ZIP package of stored entries.
pub(crate) fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer.start_file(*name, options).expect("start entry");
        writer.write_all(data).expect("write entry");
    }
    writer.finish().expect("finish zip").into_inner()
}
pub(crate) fn png_chunk(kind: [u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(data.len())
        .expect("a small chunk")
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let mut checked = kind.to_vec();
    checked.extend_from_slice(data);
    out.extend_from_slice(&crc32fast::hash(&checked).to_be_bytes());
    out
}
