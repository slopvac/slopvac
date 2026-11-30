//! The fields of a plugin manifest that the plugin host reads itself.
//!
//! `slopvac-packs` owns the full validation of `slopvac-plugin.toml`, and this crate cannot
//! depend on it, because `slopvac-packs` depends on this crate. Sync checks the kind that a
//! manifest declares against the lock, and extraction derives the executable set of an archive
//! from `runtime` and `command` in the `[plugin]` table. Unknown keys are ignored here. A field
//! of another type than the manifest schema gives reads as absent, except `kind`, which must be a
//! string. The TOML error is never kept, because it can quote the manifest.

use crate::lock::PackId;
use crate::sync::{NoKind, SyncError};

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
}

/// The executable set of an archive: the `command` of a native code plugin, named by the
/// archive's own `manifest`, when `is_file` says it is a regular file of the archive. Any other
/// manifest, and a missing or unreadable one, gives none. The command is compared byte for byte
/// with the normalised entry paths, so `./bin/run` names no file.
pub(crate) fn entry_point(
    manifest: Option<&[u8]>,
    is_file: impl Fn(&str) -> bool,
) -> Option<String> {
    #[cfg(feature = "test-support")]
    if manifest.is_some() {
        READS.with(|n| n.set(n.get() + 1));
    }
    let head = ManifestHead::read(manifest).ok()?;
    let command = head.native_command()?;
    is_file(command).then(|| command.to_owned())
}

#[cfg(feature = "test-support")]
thread_local! {
    static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many manifests [`entry_point`] has parsed on this thread.
#[cfg(feature = "test-support")]
pub(crate) fn entry_point_reads() -> usize {
    READS.with(std::cell::Cell::get)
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

    const NATIVE: &[u8] = b"kind = \"code\"\n[plugin]\ncommand = \"bin/run\"\n";

    #[rstest]
    #[case::a_file_of_the_archive(Some(NATIVE), true, Some("bin/run"))]
    #[case::not_a_file_of_the_archive(Some(NATIVE), false, None)]
    #[case::no_manifest(None, true, None)]
    #[case::not_toml(Some(&b"kind = ["[..]), true, None)]
    fn the_entry_point_is_the_native_command_when_the_archive_holds_it(
        #[case] manifest: Option<&[u8]>,
        #[case] held: bool,
        #[case] want: Option<&str>,
    ) {
        let got = entry_point(manifest, |path| held && path == "bin/run");
        assert_eq!(got.as_deref(), want);
    }
}
