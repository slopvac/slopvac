//! Writes `_core.pyi`, the stub of `slopvac_plugin._core`, into the package's source tree.
//! `scripts/generated.py` runs it (entry `py-sdk-stub`).
//!
//! `StubInfo::generate` would write `_core/__init__.pyi`. The docs site, the CI path filter
//! and the docs workflow name `_core.pyi`, so this binary asks the same `StubInfo` for the
//! module and writes the single file itself.

use std::{fs, io};

const MODULE: &str = "slopvac_plugin._core";

fn main() -> pyo3_stub_gen::Result<()> {
    let info = _core::stub_info()?;
    let module = info
        .modules
        .get(MODULE)
        .ok_or_else(|| io::Error::other(format!("the generator found no items in `{MODULE}`")))?;
    let dest = info.python_root.join("slopvac_plugin/_core.pyi");
    fs::write(
        dest,
        module.format_with_config(info.config.use_type_statement),
    )?;
    Ok(())
}
