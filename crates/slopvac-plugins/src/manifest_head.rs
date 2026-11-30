//! The fields of a plugin manifest that the plugin host reads itself.
//!
//! `slopvac-packs` owns the full validation of `slopvac-plugin.toml`, and this crate cannot
//! depend on it, because `slopvac-packs` depends on this crate. Sync checks the kind that a
//! manifest declares against the lock, and extraction derives the executable set of an archive
//! from `runtime` and `command` in the `[plugin]` table. Unknown keys are ignored here. A field
//! of another type than the manifest schema gives reads as absent, except `kind`, which must be a
//! string. The TOML error is never kept, because it can quote the manifest.

use std::collections::BTreeSet;

use crate::lock::{MAX_API_VERSION, MAX_REQUIRES, PackId};
use crate::sync::{FieldFault, NoKind, SyncError};

/// The fields of a plugin manifest that this crate reads, from the bytes that a hashing pass
/// captured.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ManifestHead {
    kind: String,
    table: toml::Table,
}

/// Why a manifest gives no head, before a plugin id is attached.
enum Fault {
    NoKind(NoKind),
    NotUtf8(std::str::Utf8Error),
}

impl ManifestHead {
    /// Read the manifest of plugin `id`, or `None` when its tree has none.
    ///
    /// # Errors
    /// [`SyncError::ManifestNoKind`] when the manifest is missing, is not TOML, has a `kind`
    /// that is not a string, or names no `kind`; [`SyncError::ManifestNotUtf8`] when it is not
    /// UTF-8. Neither keeps the TOML error.
    pub fn parse(id: &PackId, manifest: Option<&[u8]>) -> Result<Self, SyncError> {
        Self::read(manifest).map_err(|fault| match fault {
            Fault::NoKind(reason) => SyncError::ManifestNoKind {
                id: id.clone(),
                reason,
            },
            Fault::NotUtf8(source) => SyncError::ManifestNotUtf8 {
                id: id.clone(),
                source,
            },
        })
    }

    fn read(manifest: Option<&[u8]>) -> Result<Self, Fault> {
        let bytes = manifest.ok_or(Fault::NoKind(NoKind::Missing))?;
        let text = std::str::from_utf8(bytes).map_err(Fault::NotUtf8)?;
        let table: toml::Table =
            toml::from_str(text).map_err(|_| Fault::NoKind(NoKind::NotToml))?;
        let kind = match table.get("kind") {
            None => return Err(Fault::NoKind(NoKind::NotNamed)),
            Some(toml::Value::String(kind)) => kind.clone(),
            Some(_) => return Err(Fault::NoKind(NoKind::NotToml)),
        };
        Ok(Self { kind, table })
    }

    /// The `kind` the manifest declares.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// `runtime` in the `[plugin]` table, when it is a string.
    #[must_use]
    pub fn runtime(&self) -> Option<&str> {
        self.plugin()?.get("runtime")?.as_str()
    }

    /// `command` in the `[plugin]` table, when it is a string.
    #[must_use]
    pub fn command(&self) -> Option<&str> {
        self.plugin()?.get("command")?.as_str()
    }

    /// The `command` of a native code plugin: the kind is `code`, and `runtime` is absent or
    /// `native`. Any other manifest has none.
    #[must_use]
    pub fn native_command(&self) -> Option<&str> {
        if self.kind != "code" {
            return None;
        }
        match self.plugin()?.get("runtime") {
            None => {}
            Some(runtime) if runtime.as_str() == Some("native") => {}
            Some(_) => return None,
        }
        self.command()
    }

    fn plugin(&self) -> Option<&toml::Table> {
        self.table.get("plugin")?.as_table()
    }

    /// The `id` the manifest declares, when it is a string.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.table.get("id")?.as_str()
    }

    /// The `version` the manifest declares, when it is a string.
    #[must_use]
    pub fn version(&self) -> Option<&str> {
        self.table.get("version")?.as_str()
    }

    /// `slopvac_api` and the ids in `requires`, checked against the rules of a lock entry, so a
    /// value the lock refuses never reaches it. The ids come back sorted, each once: the lock
    /// keeps the set of ids, and two requirements on one id name one plugin. A manifest with no
    /// `requires` requires nothing.
    ///
    /// # Errors
    /// [`SyncError::ManifestField`] for plugin `id`, naming the field and a [`FieldFault`].
    /// The error never carries the manifest's text.
    pub fn lock_fields(&self, id: &PackId) -> Result<(u64, Vec<PackId>), SyncError> {
        let fault = |field, fault| SyncError::ManifestField {
            id: id.clone(),
            field,
            fault,
        };
        let api = self
            .table
            .get("slopvac_api")
            .and_then(toml::Value::as_integer)
            .and_then(|api| u64::try_from(api).ok())
            .filter(|api| (1..=MAX_API_VERSION).contains(api))
            .ok_or_else(|| fault("slopvac_api", FieldFault::ApiRange))?;
        let entries = match self.table.get("requires") {
            None => &Vec::new(),
            Some(toml::Value::Array(entries)) => entries,
            Some(_) => return Err(fault("requires", FieldFault::IdInvalid)),
        };
        let mut ids = BTreeSet::new();
        for entry in entries {
            let required = entry
                .as_table()
                .and_then(|t| t.get("id"))
                .and_then(toml::Value::as_str)
                .and_then(|text| text.parse::<PackId>().ok())
                .ok_or_else(|| fault("requires", FieldFault::IdInvalid))?;
            ids.insert(required);
        }
        if ids.len() > MAX_REQUIRES {
            return Err(fault("requires", FieldFault::TooMany));
        }
        Ok((api, ids.into_iter().collect()))
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn head(text: &str) -> ManifestHead {
        let id: PackId = "a".parse().expect("a valid id");
        ManifestHead::parse(&id, Some(text.as_bytes())).expect("a manifest with a kind")
    }

    #[rstest]
    #[case::native_by_default(
        "kind = \"code\"\n[plugin]\ncommand = \"bin/run\"\n",
        Some("bin/run")
    )]
    #[case::native_named(
        "kind = \"code\"\n[plugin]\nruntime = \"native\"\ncommand = \"bin/run\"\n",
        Some("bin/run")
    )]
    #[case::python(
        "kind = \"code\"\n[plugin]\nruntime = \"python\"\ncommand = \"run.py\"\n",
        None
    )]
    #[case::runtime_not_a_string(
        "kind = \"code\"\n[plugin]\nruntime = 1\ncommand = \"bin/run\"\n",
        None
    )]
    #[case::data("kind = \"data\"\n[plugin]\ncommand = \"bin/run\"\n", None)]
    #[case::no_plugin_table("kind = \"code\"\n", None)]
    #[case::plugin_not_a_table("kind = \"code\"\nplugin = \"bin/run\"\n", None)]
    #[case::command_not_a_string("kind = \"code\"\n[plugin]\ncommand = [\"bin/run\"]\n", None)]
    fn the_native_command_needs_a_code_plugin_with_the_native_runtime(
        #[case] text: &str,
        #[case] want: Option<&str>,
    ) {
        assert_eq!(head(text).native_command(), want);
    }
}
