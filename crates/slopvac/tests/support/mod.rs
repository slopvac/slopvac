//! Helpers shared by the installed-binary tests.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "shared test support: a failed fixture or spawn is a failed test, and not every \
              test binary that declares `mod support;` reaches every helper"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde_json::Value;

pub(crate) mod archive;
pub(crate) mod git;
pub(crate) mod lsp;

#[allow(
    dead_code,
    reason = "not every test binary that declares `mod support;` needs a neutral cwd"
)]
static NEUTRAL: LazyLock<PathBuf> = LazyLock::new(|| {
    // A static is never dropped, so a `TempDir` here would stay behind after every test
    // process. One fixed empty directory, shared by all of them, leaves a single entry.
    let dir = std::env::temp_dir().join("slopvac-test-neutral-cwd");
    fs::create_dir_all(&dir).expect("create the neutral directory");
    dir
});

/// A directory with no `slopvac.toml` on its path to the root. Cargo runs tests inside the
/// repository, whose own config would otherwise apply to every `--stdin` run.
#[allow(
    dead_code,
    reason = "not every test binary that declares `mod support;` needs a neutral cwd"
)]
pub(crate) fn neutral_dir() -> &'static Path {
    NEUTRAL.as_path()
}

/// A validator for the published `lint-report` schema.
#[allow(dead_code, reason = "not every test binary validates reports")]
pub(crate) fn report_validator() -> jsonschema::Validator {
    published_validator("lint-report.schema.json")
}

/// A validator for the published `explain-config` schema.
#[allow(
    dead_code,
    reason = "not every test binary validates explain-config documents"
)]
pub(crate) fn explain_config_validator() -> jsonschema::Validator {
    published_validator("explain-config.schema.json")
}

/// A validator for the published schema file `root`, such as `"doctor-report.schema.json"`.
/// Every file of `schemas/v3` is registered under its `$id`, so any `$ref` between them resolves.
#[allow(
    dead_code,
    reason = "not every test binary validates a published schema"
)]
pub(crate) fn published_validator(root: &str) -> jsonschema::Validator {
    let schema = read_schema(root);
    build_validator(&schema, None)
}

/// A validator for `schema`, which is not a published file (for example one derived from a Rust
/// type). The published files are registered under their `$id`, except the one that has the same
/// `$id` as `schema`: `schema` stands in for it.
#[allow(dead_code, reason = "not every test binary validates a derived schema")]
pub(crate) fn derived_validator(schema: &Value) -> jsonschema::Validator {
    build_validator(schema, schema["$id"].as_str())
}

/// The parsed published schema file `name`.
fn read_schema(name: &str) -> Value {
    let path = schema_dir().join(name);
    serde_json::from_str(&fs::read_to_string(path).expect("schema file")).expect("schema json")
}

fn schema_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3")
}

fn build_validator(schema: &Value, skip_id: Option<&str>) -> jsonschema::Validator {
    let mut registry = jsonschema::Registry::new();
    for entry in fs::read_dir(schema_dir()).expect("read schemas/v3") {
        let path = entry.expect("directory entry").path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let name = path.file_name().expect("file name").to_string_lossy();
        let doc = read_schema(&name);
        let id = doc["$id"].as_str().expect("$id").to_owned();
        if skip_id == Some(id.as_str()) {
            continue;
        }
        registry = registry.add(id, doc).expect("register schema");
    }
    let registry = registry.prepare().expect("prepare registry");
    jsonschema::options()
        .with_registry(&registry)
        .build(schema)
        .expect("compile schema")
}

/// The JSON bodies of the LSP frames in `output`.
#[allow(dead_code, reason = "not every test binary drives the language server")]
pub(crate) fn lsp_bodies(output: &str) -> Vec<Value> {
    let mut bodies = Vec::new();
    let mut rest = output;
    while let Some(at) = rest.find("Content-Length: ") {
        let after = &rest[at + "Content-Length: ".len()..];
        let (length, tail) = after.split_once("\r\n\r\n").expect("a frame header");
        let length: usize = length.trim().parse().expect("a length");
        bodies.push(serde_json::from_str(&tail[..length]).expect("a JSON body"));
        rest = &tail[length..];
    }
    bodies
}
