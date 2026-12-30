//! The `.slopvac/plugins.lock` file (contract: `docs/contract/plugins.md`, section 7).
//!
//! # Limits
//!
//! The reader is a trust boundary: a pull request can change the file. It
//! rejects input over [`MAX_LOCK_BYTES`] (1 MiB) before it parses TOML, then
//! more than [`MAX_PLUGINS`] (1,000) plugins, more than [`MAX_REQUIRES`] (256)
//! `requires` entries in a plugin and any string over [`MAX_STRING_BYTES`]
//! (4 KiB; plugin ids, sources and versions are checked wherever they are built).
//! `slopvac_api` runs from 1 to [`MAX_API_VERSION`] (`u32::MAX`, the bound the
//! manifest and the index share). [`Lockfile::new`] also refuses entries whose canonical text
//! would pass [`MAX_LOCK_BYTES`], because escaping can make text longer. Values
//! under ignored `x-` keys are bounded only by the input cap. Text from the file that appears in an error is escaped, so control
//! and bidirectional characters cannot forge output.
//!
//! Everything here is pure, except [`read_project_lock`], which reads the file: no network, no extraction. The sync
//! code produces [`ResolvedPlugin`] lists and feeds them to [`diff()`]; the update
//! code feeds available versions to [`outdated()`].

mod diff;
mod model;
mod outdated;
mod parse;
mod read;
mod write;

pub use diff::{
    Change, ConfiguredPlugin, ConfiguredSource, Delta, LockDiff, OutOfRange, ResolvedPlugin,
    config_drift, diff, entry_drift,
};
pub use model::{
    Digest, KeyId, LockError, LockedPlugin, Lockfile, MAX_API_VERSION, MAX_LOCK_BYTES, MAX_PLUGINS,
    MAX_REQUIRES, MAX_STRING_BYTES, NotBefore, PluginId, PluginKind, Signature, Source, SourceKind,
    ValueError,
};
pub use outdated::{OutdatedLockedPlugin, outdated, parse_version_req};
pub use parse::LOCK_SCHEMA_VERSION;
pub use read::{LockFailure, LockReadError, Result as LockReadResult, read_project_lock};
#[cfg(feature = "test-support")]
pub use read::{LockReadObservation, observe_lock_reads};
pub use semver::{Version, VersionReq};
