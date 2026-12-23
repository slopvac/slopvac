//! Links the `_core` cdylib as a Python extension module on every host.
//!
//! maturin passes these flags for the wheel. The `stub_gen` binary builds the cdylib with a
//! plain `cargo build`, and macOS needs `-undefined dynamic_lookup` there too, because the
//! `extension-module` feature leaves libpython unlinked. pyo3 documents this call for build
//! scripts. It prints no flag on Linux and Windows.

fn main() {
    pyo3_build_config::add_extension_module_link_args();
}
