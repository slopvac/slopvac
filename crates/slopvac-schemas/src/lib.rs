//! Generates the `schemas/v3` JSON Schemas, the reference data files and the migration guide
//! from the Rust types. CI and the pre-push hook run `task generated`, which regenerates
//! every committed generated file and fails on any difference in git.
//!
//! [`ARTIFACTS`] lists each generated file. [`generate`] builds every file in memory: it
//! links each `$defs` entry that another file owns to that file, then writes canonical JSON
//! ([`to_canonical_json`]). [`write()`] stores the result under a repository root and
//! deletes the schema files that no artifact generates.

mod artifacts;
mod canonical;
mod error;
mod files;
mod link;
mod plugin_files;

pub use artifacts::{ARTIFACTS, Artifact};
pub use canonical::to_canonical_json;
pub use error::{Error, Result};
pub use files::{Generated, SCHEMA_DIR, Written, generate, generate_from, write};
pub use link::{link_shared_defs, link_shared_defs_keeping};
