//! Helpers shared by the cargo-fuzz targets in `fuzz_targets/`.
//!
//! A target that needs more than a few lines of setup puts it here, so that the next
//! target over the same boundary reuses it. Each module names the targets that use it.

pub mod budget;
pub mod bundle;
pub mod cap;
pub mod cases;
pub mod claims;
pub mod contract;
pub mod diagram;
pub mod document;
pub mod extends;
pub mod frame;
pub mod known_panics;
pub mod lsp;
pub mod lsp_script;
pub mod lsp_wire;
pub mod migrate;
pub mod office;
pub mod pins;
pub mod reply;
pub mod signed;
pub mod term_work;
pub mod terms;
pub mod text;
pub mod zipwrite;
