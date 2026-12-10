//! The message of a plugin refusal that carries no code of its own.

use slopvac_messages::{Catalog, Entry};

/// A plugin that did not load.
#[derive(Debug, Catalog)]
pub(crate) enum PluginLoadMessage {
    /// The refusal has no code of its own. The text renders nowhere today: the code reaches a
    /// debug log and the skip reason of a run.
    #[code("plugin-not-loaded")]
    #[message("the plugin did not load")]
    NotLoaded,
}

/// Entries of [`PluginLoadMessage`], for the registry.
pub(crate) fn message_entries() -> &'static [Entry] {
    <PluginLoadMessage as Catalog>::entries()
}
