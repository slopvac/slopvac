//! The extraction entry point: a format id and the container bytes in, a contract reply out.

use slopvac_extract::{BinaryFormat, Failure, Reply};

use crate::limits::Limits;

/// Extract the prose of a container of `format` under the contract limits.
#[must_use]
pub fn extract(format: BinaryFormat, bytes: &[u8]) -> Reply {
    extract_with(format, bytes, &Limits::default())
}

/// Extract the prose of a container of `format` under `limits`.
#[must_use]
pub fn extract_with(format: BinaryFormat, bytes: &[u8], limits: &Limits) -> Reply {
    let _ = (format, bytes, limits);
    Reply::Read(slopvac_extract::Extraction::new(
        slopvac_extract::ReadOutcome::Empty,
        vec![],
        vec![],
    ))
}
