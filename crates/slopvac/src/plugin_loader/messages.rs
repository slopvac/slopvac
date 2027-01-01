//! The message of a plugin refusal that carries no code of its own.

use slopvac_messages::{Catalog, Entry};

/// A plugin that did not load.
#[derive(Debug, Catalog)]
pub(crate) enum PluginLoadMessage {
    /// The refusal has no code of its own. The code labels the refusal's own text on standard
    /// error and in the report's `notices`, and is the `code` of the plugin in `plugins list`;
    /// the text of this entry renders nowhere.
    #[code("plugin-not-loaded")]
    #[message("the plugin did not load")]
    NotLoaded,
}

/// Entries of [`PluginLoadMessage`], for the registry.
pub(crate) fn message_entries() -> &'static [Entry] {
    <PluginLoadMessage as Catalog>::entries()
}
