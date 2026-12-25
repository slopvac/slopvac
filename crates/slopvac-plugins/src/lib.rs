//! Plugin discovery, execution and distribution.
//!
//! The plugin host speaks JSON-RPC 2.0 over stdio with Content-Length
//! framing. Its contract is `docs/contract/plugin-protocol.md`. The host runs
//! no async runtime: it uses one set of threads per plugin and
//! `crossbeam-channel` deadlines. Threat-model controls are in
//! `docs/contract/threat-model.md`.
//!
//! The other modules: the OCI client ([`oci`]), the `.slopvac/plugins.lock`
//! model ([`lock`]: strict reader, canonical writer, drift diff and the
//! `outdated` query), [`sync`] (install the lock, status, CI check), the pack
//! [`index`] reader, builder and search, the [`trust`] store and spawn
//! gate, the signed revocation list with its cache ([`revoke`]), managed
//! Python environments for plugins ([`pyenv`]), [`update`], which moves the
//! lock to newer in-range versions, and the artifact that `plugins build`
//! writes ([`author`]).
#![allow(
    clippy::allow_attributes_without_reason,
    clippy::expect_used,
    clippy::print_stderr,
    reason = "TEMPORARY: burn-down in slopvac-8l4.2.32"
)]

mod add;
pub mod api;
pub mod apply;
pub mod author;
mod binary;
pub mod budget;
mod cause;
mod cli;
pub mod error;
mod error_codes;
pub mod extract;
pub mod frame;
pub mod hooks;
pub mod host;
mod in_flight;
pub mod index;
pub mod launch;
pub mod lock;
mod manifest_head;
mod messages;
pub mod oci;
mod output;
pub mod process;
pub mod protocol;
pub mod provenance;
pub mod publish;
pub mod pyenv;
mod redacted;
pub mod revoke;
mod run_copy;
pub mod sign;
pub mod strict;
pub mod sync;
pub mod trust;
mod typed;
pub mod update;

#[cfg(test)]
mod code_totality;
#[cfg(test)]
mod protocol_corpus;

pub use add::panic_is_contained;
pub use api::{DocOutcome, plan_batches};
pub use budget::{BudgetCaps, RunBudget};
pub use cli::{
    Dirs, IndexSearch, Inventory, JSON_COMMANDS, LoadError, PluginLoader, ProjectConfig, Runner,
    command, command_with, config_id, config_range, config_source, preflight, push_with_notices,
    run, run_json, run_with_notices, search_command, search_indexes, search_json,
    search_with_notices, select_indexes, write_empty_search_json, write_failed_json,
    write_publish_json,
};
pub use error::{CompleteError, PluginError, Refusal, RpcError, StartError, TrustTarget};
pub use error_codes::{HostCodeRow, ProtocolCodes, RpcCodeRow, protocol_codes};
pub use host::{
    DrainHook, HostConfig, Launch, Plugin, PluginSpec, ReadHook, RunCaps, Shutdown, SpawnGate,
    StderrLog, Timeouts,
};
pub use in_flight::InFlightBudget;
pub use manifest_head::{MAX_PLUGIN_MANIFEST_BYTES, ManifestHead};
pub use messages::cli::{Redacted, Reported, RunError};
pub use messages::message_entries;
pub use messages::sdk::{TS_SDK_MESSAGES_DIR, TS_SDK_MESSAGES_FILE, ts_sdk_messages_module};
pub use output::{CommandName, ListedFailure, ListedProvides, PluginsOutput, PublishResult};
pub use process::{Teardown, kill_all_live};
pub use protocol::{HookKind, PluginDeclaration, ProtocolMessage};
pub use redacted::ExternalPath;
