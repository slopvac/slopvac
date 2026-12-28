//! Pack manifests and the namespaced registries that hold what packs provide.
//!
//! [`Manifest::parse`] reads a `slopvac-plugin.toml` under the contract in
//! `docs/contract/plugins.md`, and [`Registry`] keeps named items by qualified
//! name (`<pack>:<name>`) with the [`Provenance`] that supplied each one.

mod budget;
mod code_plugin;
mod core;
mod error;
mod expand;
mod genre_layer;
mod manifest;
mod messages;
mod name;
mod pack;
mod pack_id;
mod problem;
mod provenance;
mod registry;
mod source;
mod source_cause;
mod synced;

pub use budget::{
    Budget, Limits, MAX_PACK_BYTES, MAX_PACK_FILES, MAX_RUN_BYTES, MAX_RUN_JIT_BYTES,
    MAX_RUN_PATTERN_BYTES, MAX_RUN_RULES,
};
pub use code_plugin::{
    CodePluginContext, CodePluginError, ManifestRuntimes, load_code_plugin, python_runtime,
};
pub use core::{core_provides, core_source};
pub use error::{PackError, TreePath};
pub use expand::{
    EXCLUDED_SCAN_BUDGET, EXCLUDED_SCAN_DEPTH, ExcludedInput, GLOB_MAX_ALTERNATIVES,
    GLOB_MAX_BYTES, GLOB_MAX_DEPTH, excluded_input,
};
pub use messages::{
    TooLargePart, harness_collision, harness_collision_code, harness_collision_concerns,
    message_entries,
};
pub use pack::{LoadedPack, PackStyles, Packs, PrimeSnippet, expanded_provides, stem};
pub use problem::{ArtifactFault, RuleFault, RuleProblem};
pub use source::{
    DirSource, EmbeddedSource, FileTable, MANIFEST_FILE, MemorySource, PackSource, SourceError,
    is_excluded, list_files_in,
};
pub use source_cause::{SourceCause, source_phrase_entries};
#[cfg(feature = "test-support")]
pub use synced::load_synced_observed;
pub use synced::{
    LivePins, SyncedError, Trust, TrustQuery, TrustQueryError, TrustSubject, check_installed_data,
    checked_signer, installed_provides, load_synced, load_synced_within,
};

pub use manifest::{
    BINARY_EXTRACTOR_KIND, BINARY_FORMATS, EXTRACTOR_KIND, HookDecl, MANIFEST_SCHEMA_VERSION,
    Manifest, ManifestError, PackKind, PackPath, PluginRuntime, PluginTable, Provides, RECIPE_KIND,
    Requirement, TAGGER_KIND,
};
pub use name::{NameError, QualifiedName};
pub use pack_id::{PackIdError, from_lock_id, to_lock_id};
pub use provenance::{Provenance, Source};
pub use registry::{Entry, Reference, Registry, RegistryError};
