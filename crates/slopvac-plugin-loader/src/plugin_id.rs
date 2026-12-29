//! The boundary between the two plugin id types: the model's `PluginId` and the lock file's.
//!
//! Both follow `common.schema.json#/$defs/PluginId`. The lock type also caps the length, so a
//! model id longer than the cap does not convert. The two types merge in a later change.

use slopvac_model::PluginId;
use slopvac_plugins::lock::PluginId as LockPluginId;

/// A plugin id that the other type refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a plugin id")]
pub struct PluginIdError;

/// Convert the lock file's plugin id to the model's.
pub fn from_lock_id(id: &LockPluginId) -> Result<PluginId, PluginIdError> {
    PluginId::new(id.as_str()).map_err(|_| PluginIdError)
}

/// Convert the model's plugin id to the lock file's.
pub fn to_lock_id(id: &PluginId) -> Result<LockPluginId, PluginIdError> {
    id.as_str().parse().map_err(|_| PluginIdError)
}
