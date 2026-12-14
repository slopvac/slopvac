//! Helpers shared by the installed-binary tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde_json::Value;

pub(crate) mod git;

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
    published_validator("lint-report.schema.json", &["common.schema.json"])
}

/// A validator for the published `explain-config` schema.
#[allow(
    dead_code,
    reason = "not every test binary validates explain-config documents"
)]
pub(crate) fn explain_config_validator() -> jsonschema::Validator {
    published_validator(
        "explain-config.schema.json",
        &["common.schema.json", "lint-report.schema.json"],
    )
}

/// A validator for the published schema `file`, with the published schemas `links` that it
/// references registered under their ids.
fn published_validator(file: &str, links: &[&str]) -> jsonschema::Validator {
    let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3");
    let read = |name: &str| -> Value {
        serde_json::from_str(&fs::read_to_string(schemas.join(name)).expect("schema file"))
            .expect("schema json")
    };
    let mut registry = jsonschema::Registry::new();
    for link in links {
        registry = registry
            .add(
                format!("https://srobroek.github.io/slopvac/schemas/v3/{link}"),
                read(link),
            )
            .expect("register a linked schema");
    }
    let registry = registry.prepare().expect("prepare registry");
    jsonschema::options()
        .with_registry(&registry)
        .build(&read(file))
        .expect("compile the published schema")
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
