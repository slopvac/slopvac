//! Writes `_core.pyi`, the stub of `slopvac_plugin._core`, into the package's source tree.
//! `scripts/generated.py` runs it (entry `py-sdk-stub`).
//!
//! The binary builds the crate's cdylib with the `stub-gen` feature, which turns on pyo3's
//! `experimental-inspect` and so embeds a description of the module in the library.
//! pyo3-introspection reads that description back and renders the stub.

use std::env::consts::DLL_SUFFIX;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

use pyo3_introspection::{introspect_cdylib, module_stub_files};
use serde_json::Value;
use slopvac_fs::fork_fence::FencedCommand as _;

const MODULE: &str = "_core";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let cdylib = build_cdylib()?;
    let module = introspect_cdylib(&cdylib, MODULE)?;
    // The top module's stub is `__init__.pyi`; `_core` has no submodules, so it is the only
    // file, written as `_core.pyi`.
    let mut files = module_stub_files(&module);
    // A developer tool: these errors report an impossible shape of the module to a contributor,
    // not user text. They avoid `format!`, which the `user-text-literal` rule would flag, and
    // `panic!`, which clippy's `panic` lint denies.
    let stub = files
        .remove(Path::new("__init__.pyi"))
        .ok_or_else(|| io::Error::other("the `_core` module has no `__init__.pyi` stub"))?;
    if !files.is_empty() {
        let extra: Vec<_> = files
            .keys()
            .map(|path| path.display().to_string())
            .collect();
        let message = ["unexpected submodule stubs:", &extra.join(", ")].join(" ");
        return Err(io::Error::other(message).into());
    }
    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/slopvac-plugin/src/slopvac_plugin/_core.pyi");
    fs::write(dest, stub)?;
    Ok(())
}

/// Builds the crate's library with the `stub-gen` feature and returns the cdylib's path, as
/// Cargo's `compiler-artifact` message names it.
fn build_cdylib() -> Result<PathBuf> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut child = Command::new(cargo)
        .args([
            "build",
            "--quiet",
            "--locked",
            "--message-format=json",
            "-p",
            env!("CARGO_PKG_NAME"),
            "--features",
            "stub-gen",
            "--lib",
        ])
        .stdout(Stdio::piped())
        .spawn_fenced()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("cargo build has no standard output"))?;
    let mut cdylib = None;
    for line in BufReader::new(stdout).lines() {
        let message: Value = serde_json::from_str(&line?)?;
        if message["reason"] != "compiler-artifact" || message["target"]["name"] != MODULE {
            continue;
        }
        cdylib = message["filenames"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|file| file.ends_with(DLL_SUFFIX))
            .map(PathBuf::from);
    }
    if !child.wait()?.success() {
        return Err(io::Error::other("cargo build failed").into());
    }
    cdylib.ok_or_else(|| io::Error::other("cargo build reported no cdylib for `_core`").into())
}
