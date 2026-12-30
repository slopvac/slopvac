//! The fields of a plugin manifest that the plugin host reads itself.
//!
//! `slopvac-plugin-loader` owns the full validation of `slopvac-plugin.toml`, and this crate cannot
//! depend on it, because `slopvac-plugin-loader` depends on this crate. Sync compares `kind`, `slopvac_api` and the ids in
//! `requires` against the lock. `plugins update` checks `id`, `version` and `kind`, records
//! `slopvac_api` and `requires` in the lock, and reads the declaration of a code plugin to show
//! how it differs from the version the user trusted. Extraction derives the executable set of
//! an archive from `runtime` and `command` in the `[plugin]` table. Unknown keys are ignored
//! here. A field of another type than the manifest schema gives reads as absent, except `kind`,
//! which must be a string. The TOML error is never kept, because it can quote the manifest.

use std::collections::BTreeSet;

use crate::lock::{MAX_API_VERSION, MAX_REQUIRES, PluginId, PluginKind, Version};
use crate::protocol::PluginDeclaration;
use crate::sync::{FieldFault, NoKind, SyncError};

/// Largest `slopvac-plugin.toml`, in bytes. The loader's reader and the install-time reader
/// ([`ManifestHead::parse`]) refuse a manifest over it, so a plugin that `plugins add` or
/// `plugins update` locks is one that the loader can read.
pub const MAX_PLUGIN_MANIFEST_BYTES: u64 = 256 * 1024;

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
    /// UTF-8. Neither keeps the TOML error. A manifest over [`MAX_PLUGIN_MANIFEST_BYTES`] is
    /// [`NoKind::TooLarge`], the cap of the loader's reader; raw extraction (`entry_point`)
    /// does not apply the cap.
    pub fn parse(id: &PluginId, manifest: Option<&[u8]>) -> Result<Self, SyncError> {
        let over_cap = manifest.is_some_and(|bytes| {
            u64::try_from(bytes.len()).map_or(true, |n| n > MAX_PLUGIN_MANIFEST_BYTES)
        });
        let read = if over_cap {
            Err(Fault::NoKind(NoKind::TooLarge))
        } else {
            Self::read(manifest)
        };
        read.map_err(|fault| match fault {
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

    /// Check this manifest of an artifact of plugin `id`, whose statement names `version` and the
    /// artifact type of `kind` and passed verification. It must declare that id, version and kind,
    /// and a `slopvac_api` and `requires` that a lock entry can hold, so the lock entry that
    /// `plugins update` makes from it is one that sync installs. `plugins update` and
    /// `plugins publish` both check a manifest this way, after [`Self::parse`]. Returns
    /// `slopvac_api` and the ids in `requires`, as [`Self::lock_fields`] gives them.
    ///
    /// # Errors
    /// As [`Self::lock_fields`], and [`SyncError::ManifestMismatch`] naming `id`, `version` or
    /// `kind` when the manifest declares another value.
    pub(crate) fn check_verified(
        &self,
        id: &PluginId,
        version: &Version,
        kind: PluginKind,
    ) -> Result<(u64, Vec<PluginId>), SyncError> {
        let differs = |field| SyncError::ManifestMismatch {
            id: id.clone(),
            field,
        };
        if self.id() != Some(id.as_str()) {
            return Err(differs("id"));
        }
        if self
            .version()
            .and_then(|v| v.parse::<Version>().ok())
            .as_ref()
            != Some(version)
        {
            return Err(differs("version"));
        }
        if self.kind() != kind.as_str() {
            return Err(differs("kind"));
        }
        self.lock_fields(id)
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

    /// The pre-spawn declaration of a code plugin: `network`, `hooks` and `features` in the
    /// `[plugin]` table. A manifest of another kind has none, and so has one whose declaration
    /// does not have the shape of the plugin protocol's `PluginDeclaration`.
    #[must_use]
    pub(crate) fn declaration(&self) -> Option<PluginDeclaration> {
        if self.kind != "code" {
            return None;
        }
        // Through JSON, so a table given as an array is refused as in a JSON declaration
        // (`typed::from_value`); TOML's own decode reads a struct from an array.
        let plugin = serde_json::to_value(self.plugin()?).ok()?;
        if let Ok(declaration) = crate::typed::from_value::<PluginDeclaration>(&plugin) {
            Some(declaration)
        } else {
            // `plugins update` locks such a version and prints no declaration lines for it,
            // rather than refusing it. The full manifest check (`parse_plugin` in
            // `slopvac-plugin-loader`), which every load and `plugins trust` run, requires the same
            // three keys with stricter checks, so it refuses this manifest: the version can
            // never be trusted or started, and no capability that the user did not see runs.
            // The event keeps no part of the decode error, because its text can quote the
            // manifest.
            tracing::debug!(
                "plugin manifest: the [plugin] declaration does not decode; \
                 the full manifest check refuses it"
            );
            None
        }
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

    /// The `slopvac_api` the manifest declares when it is a positive integer past
    /// [`MAX_API_VERSION`]: a version no host supports, since the host API is a `u32`. Zero,
    /// negative and non-integer values are not this; [`Self::lock_fields`] refuses them.
    pub(crate) fn api_above_cap(&self) -> Option<u64> {
        let api = self
            .table
            .get("slopvac_api")
            .and_then(toml::Value::as_integer)?;
        u64::try_from(api).ok().filter(|api| *api > MAX_API_VERSION)
    }

    /// `slopvac_api` and the ids in `requires`, checked against the rules of a lock entry, so a
    /// value the lock refuses never reaches it. The ids come back sorted, each once: the lock
    /// keeps the set of ids, and two requirements on one id name one plugin. A manifest with no
    /// `requires` requires nothing.
    ///
    /// # Errors
    /// [`SyncError::ManifestField`] for plugin `id`, naming the field and a [`FieldFault`].
    /// The error never carries the manifest's text.
    pub fn lock_fields(&self, id: &PluginId) -> Result<(u64, Vec<PluginId>), SyncError> {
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
                .and_then(|text| text.parse::<PluginId>().ok())
                .ok_or_else(|| fault("requires", FieldFault::IdInvalid))?;
            ids.insert(required);
        }
        if ids.len() > MAX_REQUIRES {
            return Err(fault("requires", FieldFault::TooMany));
        }
        Ok((api, ids.into_iter().collect()))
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
    use std::fmt::Write as _;

    use rstest::rstest;

    use super::*;

    fn head(text: &str) -> ManifestHead {
        let id: PluginId = "a".parse().expect("a valid id");
        ManifestHead::parse(&id, Some(text.as_bytes())).expect("a manifest with a kind")
    }

    /// `plugins add` and `plugins update` read the manifest through [`ManifestHead::parse`], so it
    /// refuses what the loader's reader refuses: a manifest over [`MAX_PLUGIN_MANIFEST_BYTES`].
    #[rstest]
    #[case::at_the_cap(MAX_PLUGIN_MANIFEST_BYTES, true)]
    #[case::over_the_cap(MAX_PLUGIN_MANIFEST_BYTES + 1, false)]
    fn a_manifest_over_the_loader_cap_gives_no_head(#[case] len: u64, #[case] accepted: bool) {
        let mut text = String::from("kind = \"data\"\n# ");
        let pad = usize::try_from(len).expect("fits") - text.len();
        text.push_str(&"x".repeat(pad));
        assert_eq!(text.len() as u64, len);
        let id: PluginId = "a".parse().expect("a valid id");
        let got = ManifestHead::parse(&id, Some(text.as_bytes()));
        if accepted {
            got.expect("a manifest at the cap");
        } else {
            assert!(matches!(
                got,
                Err(SyncError::ManifestNoKind {
                    reason: NoKind::TooLarge,
                    ..
                })
            ));
        }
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

    fn ids(names: &[&str]) -> Vec<PluginId> {
        names
            .iter()
            .map(|n| n.parse().expect("a valid id"))
            .collect()
    }

    #[rstest]
    #[case::none("kind = \"data\"\nslopvac_api = 1\n", 1, &[])]
    #[case::sorted_once(
        "kind = \"data\"\nslopvac_api = 3\n[[requires]]\nid = \"b\"\nversion = \"^1\"\n\
         [[requires]]\nid = \"a\"\nversion = \"^1\"\n[[requires]]\nid = \"b\"\nversion = \"<2\"\n",
        3,
        &["a", "b"]
    )]
    fn the_lock_fields_are_the_api_and_the_set_of_required_ids(
        #[case] text: &str,
        #[case] api: u64,
        #[case] required: &[&str],
    ) {
        let id: PluginId = "a".parse().expect("a valid id");
        assert_eq!(
            head(text).lock_fields(&id).expect("valid lock fields"),
            (api, ids(required))
        );
    }

    #[rstest]
    #[case::api_missing("kind = \"data\"\n", "slopvac_api", FieldFault::ApiRange)]
    #[case::api_zero(
        "kind = \"data\"\nslopvac_api = 0\n",
        "slopvac_api",
        FieldFault::ApiRange
    )]
    #[case::api_negative(
        "kind = \"data\"\nslopvac_api = -1\n",
        "slopvac_api",
        FieldFault::ApiRange
    )]
    #[case::api_text(
        "kind = \"data\"\nslopvac_api = \"1\"\n",
        "slopvac_api",
        FieldFault::ApiRange
    )]
    #[case::requires_not_an_array(
        "kind = \"data\"\nslopvac_api = 1\nrequires = \"b\"\n",
        "requires",
        FieldFault::IdInvalid
    )]
    #[case::requires_entry_without_an_id(
        "kind = \"data\"\nslopvac_api = 1\n[[requires]]\nversion = \"^1\"\n",
        "requires",
        FieldFault::IdInvalid
    )]
    #[case::requires_id_not_a_plugin_id(
        "kind = \"data\"\nslopvac_api = 1\n[[requires]]\nid = \"B\"\nversion = \"^1\"\n",
        "requires",
        FieldFault::IdInvalid
    )]
    fn a_lock_field_that_no_entry_can_hold_is_refused(
        #[case] text: &str,
        #[case] want_field: &str,
        #[case] want_fault: FieldFault,
    ) {
        let id: PluginId = "a".parse().expect("a valid id");
        match head(text).lock_fields(&id) {
            Err(SyncError::ManifestField { field, fault, .. }) => {
                assert_eq!((field, fault), (want_field, want_fault));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn more_required_ids_than_a_lock_entry_holds_are_refused() {
        let mut text = String::from("kind = \"data\"\nslopvac_api = 1\n");
        for i in 0..=MAX_REQUIRES {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "writing to a `String` cannot fail"
            )]
            let _ = write!(text, "[[requires]]\nid = \"p{i}\"\nversion = \"^1\"\n");
        }
        let id: PluginId = "a".parse().expect("a valid id");
        assert!(matches!(
            head(&text).lock_fields(&id),
            Err(SyncError::ManifestField {
                field: "requires",
                fault: FieldFault::TooMany,
                ..
            })
        ));
    }

    #[rstest]
    #[case::declared(
        "id = \"a\"\nversion = \"1.2.0\"\nkind = \"data\"\n",
        Some("a"),
        Some("1.2.0")
    )]
    #[case::absent("kind = \"data\"\n", None, None)]
    #[case::not_strings("id = 1\nversion = [1]\nkind = \"data\"\n", None, None)]
    fn the_id_and_version_are_the_declared_strings(
        #[case] text: &str,
        #[case] id: Option<&str>,
        #[case] version: Option<&str>,
    ) {
        let head = head(text);
        assert_eq!((head.id(), head.version()), (id, version));
    }

    const DECLARED: &str = "kind = \"code\"\n[plugin]\ncommand = \"bin/run\"\nnetwork = true\n\
        hooks = [{ kind = \"tagger\", id = \"main\" }]\n\
        features = { required = [\"files\"], optional = [] }\n";

    #[test]
    fn the_declaration_of_a_code_plugin_is_its_network_hooks_and_features() {
        let declaration = head(DECLARED).declaration().expect("a declaration");
        assert_eq!(
            declaration,
            PluginDeclaration {
                network: true,
                hooks: vec![crate::protocol::HookDecl::new("tagger", "main")],
                features: crate::protocol::FeatureSet {
                    required: vec!["files".to_owned()],
                    optional: Vec::new(),
                },
            }
        );
    }

    #[rstest]
    #[case::data(
        "kind = \"data\"\n[plugin]\nnetwork = true\nhooks = []\n\
        features = { required = [], optional = [] }\n"
    )]
    #[case::no_plugin_table("kind = \"code\"\n")]
    #[case::network_not_a_bool(
        "kind = \"code\"\n[plugin]\nnetwork = \"yes\"\nhooks = []\n\
        features = { required = [], optional = [] }\n"
    )]
    #[case::no_features("kind = \"code\"\n[plugin]\nnetwork = false\nhooks = []\n")]
    // Every load refuses this one too: a binary-extractor hook must list its formats.
    #[case::binary_extractor_without_formats(
        "kind = \"code\"\n[plugin]\nnetwork = false\n\
        hooks = [{ kind = \"binary-extractor\", id = \"office\" }]\n\
        features = { required = [], optional = [] }
"
    )]
    // A table given as a TOML array is refused, at the top and inside a list, as in JSON.
    #[case::hook_as_array(
        "kind = \"code\"\n[plugin]\nnetwork = false\nhooks = [[\"tagger\", \"main\"]]\n\
        features = { required = [], optional = [] }\n"
    )]
    #[case::features_as_array(
        "kind = \"code\"\n[plugin]\nnetwork = false\nhooks = []\nfeatures = [[], []]\n"
    )]
    fn a_manifest_without_a_code_declaration_has_none(#[case] text: &str) {
        assert_eq!(head(text).declaration(), None);
    }
}
