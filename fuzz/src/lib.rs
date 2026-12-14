//! Helpers shared by the cargo-fuzz targets in `fuzz_targets/`.
//!
//! A target that needs more than a few lines of setup puts it here, so that the next
//! target over the same boundary reuses it. Each module names the targets that use it.

pub mod budget;
pub mod bundle;
pub mod cap;
pub mod contract;
pub mod document;
pub mod extends;
pub mod frame;
pub mod signed;
pub mod lsp;
pub mod lsp_script;
pub mod lsp_wire;
