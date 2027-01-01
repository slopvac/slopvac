//! Load a locked code plugin from its installed tree.
//!
//! `plugins trust` and `plugins status` need the files of a code plugin: the program it runs,
//! its arguments and the declaration that the trust hash covers. The manifest reader lives
//! here, so the helper does too. The binary supplies the parts only it knows: the tree hash
//! that the store verified, the `PATH` of the child and the fingerprint of the signing key.

use std::path::{Path, PathBuf};

use slopvac_plugins::EnvValue;
use slopvac_plugins::extract::ExecSource;
use slopvac_plugins::extract::TreeHash;
use slopvac_plugins::host::PluginSpec;
use slopvac_plugins::lock::{LockedPlugin, PluginKind as LockKind, SourceKind};
use slopvac_plugins::protocol::{self, FeatureSet, PluginDeclaration};
use slopvac_plugins::pyenv::{ManifestReader, PythonRuntime, RuntimeError, RuntimeResult};
use slopvac_plugins::sync::InPlace;
use slopvac_plugins::trust::VerifiedPlugin;

use crate::messages::{PackMessage, code_of};
use crate::synced::same_requires;
use crate::{Manifest, ManifestError, PluginKind, PluginPath, PluginRuntime, PluginTable};

/// What the caller knows about an installed tree and the child it will start.
#[derive(Debug, Clone)]
pub struct CodePluginContext {
    tree: TreeHash,
    exec: ExecSource,
    path_env: String,
    allowed_env: Vec<(String, EnvValue)>,
    key_fingerprint: Option<String>,
    in_place: Option<InPlace>,
}

impl CodePluginContext {
    /// A context for the tree whose hash the store verified, and the `PATH` the child gets.
    #[must_use]
    pub fn new(tree: TreeHash, path_env: impl Into<String>) -> Self {
        Self {
            tree,
            exec: ExecSource::Listed,
            path_env: path_env.into(),
            allowed_env: Vec::new(),
            key_fingerprint: None,
            in_place: None,
        }
    }

    /// Say where the tree takes its execute bits from. A git or directory plugin keeps the
    /// modes of its source ([`ExecSource::Modes`]); the default is the executable list only.
    #[must_use]
    pub const fn with_exec(mut self, exec: ExecSource) -> Self {
        self.exec = exec;
        self
    }

    /// Say that the tree is a project directory read in place. The spawn's snapshot then
    /// resolves it again from the project root through directory handles.
    #[must_use]
    pub fn with_in_place(mut self, in_place: InPlace) -> Self {
        self.in_place = Some(in_place);
        self
    }

    /// The variables the user allows the plugin, as name and value pairs read from the parent
    /// environment. The plugin receives only those whose name its manifest also lists in
    /// `env`; the default is none. `Debug` shows the names only.
    #[must_use]
    pub fn with_allowed_env(mut self, allowed: Vec<(String, EnvValue)>) -> Self {
        self.allowed_env = allowed;
        self
    }

    /// Record the fingerprint of the key that signed the plugin.
    #[must_use]
    pub fn with_key_fingerprint(mut self, fingerprint: String) -> Self {
        self.key_fingerprint = Some(fingerprint);
        self
    }

    /// The hash of the installed tree.
    #[must_use]
    pub const fn tree(&self) -> &TreeHash {
        &self.tree
    }
}

/// Why a code plugin did not load. Every text comes from the message catalog.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CodePluginError {
    /// The lock entry is for a data plugin, which has nothing to run.
    #[error("{}", PackMessage::LoaderNotCode { id: slopvac_sanitize::line(.id) })]
    NotCode {
        /// The plugin id.
        id: String,
    },
    /// The installed manifest disagrees with the lock entry.
    #[error("{}", PackMessage::ManifestMismatch { id: slopvac_sanitize::line(.id), field: String::from(*.field) })]
    Mismatch {
        /// The plugin id.
        id: String,
        /// The field that differs: `id`, `version`, `kind`, `slopvac_api` or `requires`.
        field: &'static str,
    },
    /// The command of the plugin leaves its tree, or an interpreter would read it as an option.
    #[error("{}", PackMessage::LoaderCommandUnsafe { id: slopvac_sanitize::line(.id) })]
    Command {
        /// The plugin id.
        id: String,
    },
    /// The tree has no manifest.
    #[error("{}", PackMessage::LoaderManifestUnreadable { id: slopvac_sanitize::line(.id) })]
    Unreadable {
        /// The plugin id.
        id: String,
    },
    /// Two recipe hooks of the plugin claim one harness.
    #[error("{}", crate::messages::harness_collision_in_plugin(.harness, &claimants(.id, .hooks)))]
    HarnessCollision {
        /// The plugin id.
        id: String,
        /// The harness two recipe hooks claim.
        harness: String,
        /// The ids of the hooks that claim it.
        hooks: Vec<String>,
    },
    /// The manifest breaks the contract.
    #[error("{}", PackMessage::LoaderManifestInvalid { id: slopvac_sanitize::line(.id) })]
    Manifest {
        /// The plugin id.
        id: String,
        /// What is wrong with the manifest. TODO(slopvac-8l4.12.82): as for `Unreadable`.
        #[source]
        source: ManifestError,
    },
}
/// `<plugin>:<hook>` for each hook id.
fn claimants(plugin: &str, hooks: &[String]) -> Vec<String> {
    hooks.iter().map(|h| format!("{plugin}:{h}")).collect()
}

impl CodePluginError {
    /// The stable code of the catalog text this error renders.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotCode { .. } => code_of!(LoaderNotCode { id }),
            Self::Mismatch { .. } => code_of!(ManifestMismatch { id, field }),
            Self::Command { .. } => code_of!(LoaderCommandUnsafe { id }),
            Self::Unreadable { .. } => code_of!(LoaderManifestUnreadable { id }),
            Self::HarnessCollision { .. } => code_of!(HarnessCollision { harness, claimants }),
            Self::Manifest { .. } => code_of!(LoaderManifestInvalid { id }),
        }
    }
}

type Result<T> = std::result::Result<T, CodePluginError>;

/// The verified plugin and the spec to start it, from the lock entry and the installed tree at
/// `root`. The caller owns the tree hash in `context` and has checked `root` against it; this
/// function takes the hash as given.
///
/// `manifest` is the content of `slopvac-plugin.toml` as the pass that hashed the tree read it,
/// or `None` when the tree has none. The function opens no file, so what it parses is what the
/// hash covers and a file that changes after the hash cannot change the result.
///
/// The program is the manifest `command` under `root`, the working directory is `root`, and
/// the declaration is read from the same manifest bytes that the tree hash covers. For
/// `runtime = "python"` the caller swaps in the interpreter of the managed environment.
///
/// # Errors
/// [`CodePluginError`] for a data plugin, a missing manifest, a manifest that breaks the
/// contract (this includes a `command` that leaves the tree), and a manifest whose id, version,
/// kind, `slopvac_api` or `requires` ids differ from the lock entry.
pub fn load_code_plugin(
    locked: &LockedPlugin,
    root: &Path,
    manifest: Option<&[u8]>,
    context: &CodePluginContext,
) -> Result<(VerifiedPlugin, PluginSpec)> {
    let id = locked.id.to_string();
    if locked.kind != LockKind::Code {
        return Err(CodePluginError::NotCode { id });
    }
    let bytes = manifest.ok_or_else(|| CodePluginError::Unreadable { id: id.clone() })?;
    let manifest = Manifest::from_reader(bytes).map_err(|source| match source {
        ManifestError::HarnessCollision { harness, hooks, .. } => {
            CodePluginError::HarnessCollision {
                id: id.clone(),
                harness,
                hooks,
            }
        }
        source => CodePluginError::Manifest {
            id: id.clone(),
            source,
        },
    })?;
    let mismatch = |field| CodePluginError::Mismatch {
        id: id.clone(),
        field,
    };
    if manifest.id.as_str() != locked.id.as_str() {
        return Err(mismatch("id"));
    }
    if manifest.version != locked.version {
        return Err(mismatch("version"));
    }
    if !matches!(manifest.kind, PluginKind::Code) {
        return Err(mismatch("kind"));
    }
    if u64::from(manifest.slopvac_api.get()) != locked.slopvac_api {
        return Err(mismatch("slopvac_api"));
    }
    if !same_requires(locked, &manifest) {
        return Err(mismatch("requires"));
    }
    let Some(table) = manifest.plugin else {
        return Err(mismatch("kind"));
    };
    // Relative, forward slashes, no `..` segment, and no leading dash: the program is joined
    // to the tree root, and the same text is a script argument for a Python plugin.
    if table.command.starts_with('-') || PluginPath::parse(&table.command).is_err() {
        return Err(CodePluginError::Command { id });
    }
    // The one read of the managed runtime: the gate takes it from the plugin and parses nothing.
    // A request with no Python form is kept as its typed reason: only the selection of a managed
    // launch enforces it, so trust and the plugin's data files need no Python.
    let runtime = python_runtime(&table);
    let declaration = PluginDeclaration {
        network: table.network,
        hooks: table
            .hooks
            .iter()
            .map(|h| {
                protocol::HookDecl {
                    formats: h.formats.clone(),
                    ..protocol::HookDecl::new(h.kind.clone(), h.id.clone())
                }
                .with_claims(
                    h.tags.clone(),
                    h.suffixes.clone(),
                    h.harnesses.clone(),
                )
            })
            .collect(),
        features: FeatureSet {
            required: table.features_required,
            optional: table.features_optional,
        },
    };
    let spec = PluginSpec {
        name: id.clone(),
        program: root.join(&table.command),
        args: table.args,
        cwd: root.to_path_buf(),
        declaration,
        path_env: context.path_env.clone(),
        env: context
            .allowed_env
            .iter()
            .filter(|(name, _)| table.env.contains(name))
            .cloned()
            .collect(),
    };
    let from_registry = matches!(locked.source.kind(), SourceKind::Oci(_));
    let plugin = VerifiedPlugin {
        name: id,
        version: Some(locked.version.to_string()),
        source: locked.source.to_string(),
        root: PathBuf::from(root),
        tree: context.tree.clone(),
        manifest_digest: from_registry.then(|| locked.digest.as_str().to_owned()),
        key_fingerprint: context.key_fingerprint.clone(),
        key_id: locked
            .signature
            .as_ref()
            .map(|s| s.key_id.as_str().to_owned()),
        manifest: bytes.to_vec(),
        exec: context.exec,
        runtime,
        in_place: context.in_place.clone(),
    };
    Ok((plugin, spec))
}

/// The managed Python runtime that a checked `[plugin]` table selects, or `None` for the native
/// runtime. The manifest reader has checked the request and the script path already; the
/// translation to the form uv takes can still refuse a request that semver allows.
///
/// # Errors
/// The errors of [`PythonRuntime::from_parts`], and [`RuntimeError::Invalid`] for a Python
/// table without a request, which the manifest reader never returns.
pub fn python_runtime(table: &PluginTable) -> RuntimeResult<Option<PythonRuntime>> {
    match table.runtime {
        PluginRuntime::Native => Ok(None),
        PluginRuntime::Python => {
            let python = table.python.as_deref().ok_or(RuntimeError::Invalid)?;
            PythonRuntime::from_parts(python, &table.command, &table.args).map(Some)
        }
    }
}

/// The plugin host's [`ManifestReader`] over this crate's manifest reader, for sync and status,
/// which hold manifest bytes and no parsed manifest. It selects what [`load_code_plugin`] puts
/// on a verified plugin for the same bytes.
#[derive(Debug, Clone, Copy, Default)]
pub struct ManifestRuntimes;

impl ManifestReader for ManifestRuntimes {
    fn python_runtime(&self, manifest: &[u8]) -> RuntimeResult<Option<PythonRuntime>> {
        // The manifest error can quote the file, so only its kind crosses into the host: the
        // field it points at in a Python table, which keeps that field's own reason.
        let parsed = Manifest::from_reader(manifest).map_err(|e| runtime_reason(&e, manifest))?;
        parsed.plugin.as_ref().map_or(Ok(None), python_runtime)
    }
}

/// The reason a refused manifest gives sync. In a `[plugin]` table with `runtime = "python"`, a
/// `command` that is not a script inside the plugin is [`RuntimeError::NotAScript`], and a
/// `python` that is not a plain request, such as one with whitespace, is
/// [`RuntimeError::NotARequest`]. Every other refusal is [`RuntimeError::Invalid`]. The reason
/// holds none of the file's text.
fn runtime_reason(error: &ManifestError, manifest: &[u8]) -> RuntimeError {
    let python_table = || {
        std::str::from_utf8(manifest)
            .ok()
            .and_then(|text| text.parse::<toml::Table>().ok())
            .and_then(|doc| {
                doc.get("plugin")?
                    .get("runtime")
                    .map(|r| r.as_str() == Some("python"))
            })
            .unwrap_or(false)
    };
    match error.pointer() {
        Some("/plugin/command") if python_table() => RuntimeError::NotAScript,
        Some("/plugin/python") if python_table() => RuntimeError::NotARequest,
        _ => RuntimeError::Invalid,
    }
}
