//! Helpers shared by the cargo-fuzz targets in `fuzz_targets/`.
//!
//! A target that needs more than a few lines of setup puts it here, so that the next
//! target over the same boundary reuses it. Each module names the targets that use it.

pub mod claims;
pub mod diagram;
pub mod document;
pub mod migrate;
pub mod office;
pub mod pins;
pub mod reply;
pub mod terms;
pub mod text;
pub mod zipwrite;
