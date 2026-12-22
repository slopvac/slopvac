//! Reads `schema_base` from `docs/site.toml` at build time, so every schema `$id` this crate
//! writes uses the configured base. The file may be absent (a crate built from a source
//! distribution); `schema::BASE` then falls back to the value the crate ships with. Any other
//! read error, and a file that does not parse, stops the build.

use std::path::Path;

#[path = "build/schema_base.rs"]
mod schema_base;

#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "a build script reports a broken configuration by panicking"
)]
fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets the manifest dir");
    let path = Path::new(&manifest).join("../../docs/site.toml");
    println!("cargo:rerun-if-changed={}", path.display());
    match schema_base::schema_base(std::fs::read_to_string(&path)) {
        Ok(Some(base)) => println!("cargo:rustc-env=SLOPVAC_SCHEMA_BASE={base}"),
        Ok(None) => {}
        Err(problem) => panic!("{}: {problem}", path.display()),
    }
}
