//! Qualified names: `<plugin>:<name>`.

use std::fmt;
use std::str::FromStr;

use slopvac_model::PluginId;

/// A name that is not valid. The text is raw; `Display` escapes it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    /// The plugin part is not a plugin id.
    #[error("`{}` is not a plugin id", slopvac_sanitize::line(.0))]
    Plugin(String),
    /// The local part is empty, too long, starts with something other than a letter or digit,
    /// or holds a character outside `[A-Za-z0-9._-]`.
    #[error(
        "`{}` is not a name (letters, digits, `.`, `_` and `-`, starting with a letter or digit)",
        slopvac_sanitize::line(.0)
    )]
    Local(String),
}

/// Longest name part, in bytes, so a hostile value cannot flood a message.
const MAX_NAME_BYTES: usize = 128;

pub(crate) fn is_local(s: &str) -> bool {
    let mut chars = s.chars();
    s.len() <= MAX_NAME_BYTES
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// A plugin id and a name inside that plugin, written `<plugin>:<name>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QualifiedName {
    plugin: PluginId,
    name: String,
}

impl QualifiedName {
    /// Build a qualified name, checking the local part.
    pub fn new(plugin: PluginId, name: impl Into<String>) -> Result<Self, NameError> {
        let name = name.into();
        if is_local(&name) {
            Ok(Self { plugin, name })
        } else {
            Err(NameError::Local(name))
        }
    }

    /// The owning plugin.
    #[must_use]
    pub fn plugin(&self) -> &PluginId {
        &self.plugin
    }

    /// The name inside the plugin.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl FromStr for QualifiedName {
    type Err = NameError;

    fn from_str(s: &str) -> Result<Self, NameError> {
        let (plugin, name) = s
            .split_once(':')
            .ok_or_else(|| NameError::Plugin(s.to_owned()))?;
        let plugin = PluginId::new(plugin).map_err(|_| NameError::Plugin(plugin.to_owned()))?;
        Self::new(plugin, name)
    }
}

impl fmt::Display for QualifiedName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.plugin, self.name)
    }
}
