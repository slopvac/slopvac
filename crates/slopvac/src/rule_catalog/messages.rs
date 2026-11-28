//! The messages of the rule catalogue: the error code for core rules that fail to load.

use slopvac_messages::{Catalog, Entry};

use crate::errors::CliError;

/// Why the rule catalogue cannot be built.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum RuleCatalogError {
    /// An embedded core rule file fails to load.
    #[code("rules-unavailable")]
    #[message("{detail}")]
    RulesUnavailable {
        /// The loader's own text. It names only the embedded file, never a path.
        detail: String,
    },
}

impl From<RuleCatalogError> for CliError {
    /// The code and the text both come from the catalog entry.
    fn from(error: RuleCatalogError) -> Self {
        Self::new(error.code(), slopvac_messages::render(&error))
    }
}

/// The entries of [`RuleCatalogError`], for the registry.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    <RuleCatalogError as Catalog>::entries()
}
