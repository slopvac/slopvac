//! The document that `slopvac setup --format json` prints: the plan, the check, the apply and
//! the removal of a plugin recipe or a built-in harness, and the list of harnesses (hook wiring
//! design, section 6).
//!
//! Setup keeps the stable ids here, so a consumer never parses the text report.

use schemars::JsonSchema;
use serde::Serialize;
use slopvac_model::SchemaVersion;

use crate::recipe::Row;

/// What the command did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SetupMode {
    /// `--list`: the harnesses setup can configure.
    List,
    /// No flag: the plan, with nothing written.
    Plan,
    /// `--check`: the plan compared with the tree.
    Check,
    /// `--apply`: the plan written.
    Apply,
    /// `--remove`: what the journal says the recipe wrote, removed.
    Remove,
}

/// Where a listed harness comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessSource {
    /// A harness that slopvac ships.
    BuiltIn,
    /// A harness that a listed plugin's recipe hook claims.
    Recipe,
}

/// One harness of `--list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct SetupHarness {
    /// The harness name.
    pub name: String,
    /// Where it comes from.
    pub source: HarnessSource,
    /// The files a built-in harness gets, relative to the root.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// The plugin of a recipe.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = slopvac_model::absent_not_null)]
    pub plugin: Option<String>,
    /// The recipe hook of a recipe.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = slopvac_model::absent_not_null)]
    pub hook: Option<String>,
    /// The route status of a recipe, as `slopvac doctor` names it: `ready`, `untrusted`,
    /// `revoked`, `hash-mismatch`, `not-installed`, `unclaimed`, `offline-refused` or a code.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = slopvac_model::absent_not_null)]
    pub status: Option<String>,
}

/// What happened to one file of a recipe plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FileState {
    /// The plan names it, and nothing was written.
    Planned,
    /// `--check`: the tree holds what the plan wants.
    Current,
    /// `--check`: the file or block is missing.
    Missing,
    /// `--check`: the file differs from the plan.
    Stale,
    /// `--check`: the file cannot be compared.
    Malformed,
    /// `--check`: a built-in harness is off.
    Disabled,
    /// `--apply`: written.
    Committed,
    /// `--apply`: the tree already held it.
    Unchanged,
    /// `--apply`: the write failed.
    Failed,
    /// `--apply`: an earlier file failed, so this one was not tried.
    NotAttempted,
    /// `--remove`: removed.
    Removed,
    /// `--remove`: a built-in skill that another harness still uses, so it stays.
    Kept,
}

/// What a plan entry does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FileAction {
    /// Create a file.
    Write,
    /// Replace the marked block of a file, or create the file.
    Merge,
    /// Remove an owned file or block.
    Remove,
}

/// One file of a recipe plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct SetupFile {
    /// What the plan does with it.
    pub action: FileAction,
    /// The path, relative to the root, as the plan names it.
    pub path: String,
    /// The byte count of the planned content. Absent for a removal.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = slopvac_model::absent_not_null)]
    pub bytes: Option<usize>,
    /// Whether the path needs `--allow-path`.
    pub needs_allow_path: bool,
    /// What happened to it.
    pub state: FileState,
    /// The content, escaped for a terminal. Present only under `--diff`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = slopvac_model::absent_not_null)]
    pub diff: Option<String>,
}

/// The document of `setup --format json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Output {
    /// Always 3.
    pub schema_version: SchemaVersion,
    /// What the command did.
    pub mode: SetupMode,
    /// The harnesses of `--list`, built-ins first. Absent for every other mode.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<SetupHarness>,
    /// The files of a plan, install, check or removal. Absent for `--list`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SetupFile>,
    /// The exit code of the command.
    pub exit: u8,
}

/// One file of a built-in install, check or removal, before it becomes a [`SetupFile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinFile {
    /// What setup does with the file.
    pub action: FileAction,
    /// The path as the root displays it.
    pub path: String,
    /// What happened to it.
    pub state: FileState,
}

impl SetupFile {
    /// The file of a built-in harness. It has no byte count, and no path needs `--allow-path`.
    #[must_use]
    pub fn builtin(file: &BuiltinFile) -> Self {
        Self {
            action: file.action,
            path: file.path.clone(),
            bytes: None,
            needs_allow_path: false,
            state: file.state,
            diff: None,
        }
    }

    /// The file of `row`; `diff` carries the content through the terminal escape.
    #[must_use]
    pub fn of(row: &Row, diff: bool) -> Self {
        Self {
            action: match row.action {
                "merge" => FileAction::Merge,
                "remove" => FileAction::Remove,
                _ => FileAction::Write,
            },
            path: row.path.clone(),
            bytes: row.bytes,
            needs_allow_path: row.needs_allow_path,
            state: match row.state {
                "current" => FileState::Current,
                "missing" => FileState::Missing,
                "stale" => FileState::Stale,
                "malformed" => FileState::Malformed,
                "disabled" => FileState::Disabled,
                "committed" => FileState::Committed,
                "unchanged" => FileState::Unchanged,
                "failed" => FileState::Failed,
                "not-attempted" => FileState::NotAttempted,
                "removed" => FileState::Removed,
                _ => FileState::Planned,
            },
            diff: row
                .content
                .as_deref()
                .filter(|_| diff)
                .map(slopvac_sanitize::terminal),
        }
    }
}
