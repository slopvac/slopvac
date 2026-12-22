//! Reads `schema_base` from `docs/site.toml` at build time, so every schema `$id` this crate
//! writes uses the configured base. The file may be absent (a crate built from a source
//! distribution); `schema::BASE` then falls back to the value the crate ships with.
#![allow(
    clippy::expect_used,
    reason = "a build script reports a broken configuration by panicking"
)]

use std::path::Path;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets the manifest dir");
    let path = Path::new(&manifest).join("../../docs/site.toml");
    println!("cargo:rerun-if-changed={}", path.display());
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() == "schema_base" {
            let base = value.trim().trim_matches('"');
            assert!(
                base.starts_with("https://")
                    && base.ends_with("/schemas/v3/")
                    && !base.contains(['"', '\n']),
                "docs/site.toml: schema_base must be an https URL ending in /schemas/v3/, got {base:?}"
            );
            println!("cargo:rustc-env=SLOPVAC_SCHEMA_BASE={base}");
        }
    }
}
