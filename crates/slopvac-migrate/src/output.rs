//! The document that `slopvac migrate --format json` prints: what the run changed or would
//! change, the findings per rule, and the settings that stop it, each with its file and line.
//!
//! A consumer reads these fields and never parses the text report. Text for a person
//! stays on the default `--format text`.

use schemars::JsonSchema;
use serde::Serialize;
use slopvac_model::SchemaVersion;

use crate::plan::{Change, ChangeKind};
use crate::{Dropped, Error, RuleDelta};

/// What the command did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(rename = "MigrateMode")]
pub enum Mode {
    /// No `--write`: the plan, with nothing written.
    Preview,
    /// `--write`: the plan written.
    Write,
    /// `--restore`: the last write undone.
    Restore,
}

/// What a migration does to one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(rename = "MigrateFileAction")]
pub enum FileAction {
    /// Create or overwrite the file.
    Write,
    /// Delete the file.
    Delete,
}

/// One file the migration edits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct FileChange {
    /// The path, relative to the project root, as the file system spells it. JSON escapes
    /// its control characters; no terminal escaping changes it. A path that is not valid UTF-8
    /// is refused with `migrate-not-utf8`, never rewritten.
    pub path: String,
    /// What happens to it.
    pub action: FileAction,
}

/// One rule whose finding count differs before and after the migration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct RuleCount {
    /// The 3.0 rule id.
    pub rule: String,
    /// Findings before the migration.
    pub before: usize,
    /// Findings after the migration.
    pub after: usize,
}

/// A 2.x setting that 3.0 cannot represent. The migration writes nothing until it is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Blocker {
    /// The stable code of the blocker.
    pub code: String,
    /// The file that holds the setting, relative to the project root, as the file system
    /// spells it.
    pub path: String,
    /// One-based line of the key.
    pub line: usize,
    /// The key path, such as `vale.binary` or `overrides[0].guidance`.
    pub key: String,
    /// Why 3.0 cannot take it.
    pub reason: String,
}

/// The failure that stopped a run other than a blocker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(rename = "MigrateFailure")]
pub struct Failure {
    /// The stable error code.
    pub code: String,
    /// The message, rendered from the message catalog and escaped for a terminal. A parser
    /// failure gives its line and description, never a line of the file.
    pub message: String,
}

/// The document of `migrate --format json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Output {
    /// Always 3.
    pub schema_version: SchemaVersion,
    /// What the command did.
    pub mode: Mode,
    /// The files the plan edits. Empty when there is nothing to migrate, when a blocker
    /// stopped the run and for `--restore`.
    pub changes: Vec<FileChange>,
    /// The rules whose finding count changed.
    pub by_rule: Vec<RuleCount>,
    /// The configs whose 2.x settings the comparison could not reproduce, so `by_rule` is
    /// incomplete there.
    pub incomplete: Vec<String>,
    /// Things to check, escaped for a terminal.
    pub warnings: Vec<String>,
    /// Config changes that are more than a plain copy, escaped for a terminal.
    pub notes: Vec<String>,
    /// The settings that stop the run, in the order the migration found them.
    pub blockers: Vec<Blocker>,
    /// How many further blockers the run left out of `blockers`.
    pub blockers_suppressed: usize,
    /// For `--restore`, how many files are back in their state before the write.
    pub restored: usize,
    /// For `--restore`, the files left as they are, relative to the project root, as the
    /// file system spells them.
    pub kept: Vec<String>,
    /// The failure that stopped the run, when it is not a blocker.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(transform = slopvac_model::absent_not_null)]
    pub error: Option<Failure>,
    /// The exit code of the command.
    pub exit: u8,
}

impl Output {
    /// An empty document for `mode`.
    #[must_use]
    pub fn new(mode: Mode) -> Self {
        Self {
            schema_version: SchemaVersion,
            mode,
            changes: Vec::new(),
            by_rule: Vec::new(),
            incomplete: Vec::new(),
            warnings: Vec::new(),
            notes: Vec::new(),
            blockers: Vec::new(),
            blockers_suppressed: 0,
            restored: 0,
            kept: Vec::new(),
            error: None,
            exit: 0,
        }
    }

    /// The document of a run that failed with `error`, exit 2.
    #[must_use]
    pub fn failed(mode: Mode, error: &Error) -> Self {
        let mut doc = Self::new(mode);
        doc.exit = 2;
        match error {
            Error::Dropped(records) => {
                let code = error.code();
                for r in records {
                    if r.suppressed > 0 {
                        doc.blockers_suppressed += r.suppressed;
                    } else {
                        doc.blockers.push(blocker(code, r));
                    }
                }
            }
            other => {
                doc.error = Some(Failure {
                    code: other.code().to_owned(),
                    message: slopvac_sanitize::line(&crate::messages::text(other)),
                });
            }
        }
        doc
    }

    /// The document of a run that stopped with `code` before the migration started, exit 2.
    /// `message` is the unescaped text of the failure.
    #[must_use]
    pub fn refused(mode: Mode, code: &str, message: &str) -> Self {
        let mut doc = Self::new(mode);
        doc.exit = 2;
        doc.error = Some(Failure {
            code: code.to_owned(),
            message: slopvac_sanitize::line(message),
        });
        doc
    }

    /// Record the files of the plan.
    pub(crate) fn set_changes(&mut self, changes: &[Change]) {
        self.changes = changes
            .iter()
            .map(|c| FileChange {
                path: c.path.to_string_lossy().into_owned(),
                action: match c.kind {
                    ChangeKind::Write => FileAction::Write,
                    ChangeKind::Delete => FileAction::Delete,
                },
            })
            .collect();
    }

    /// Record the rules whose count changed.
    pub(crate) fn set_by_rule(&mut self, rows: &[&RuleDelta]) {
        self.by_rule = rows
            .iter()
            .map(|r| RuleCount {
                rule: slopvac_sanitize::line(&r.rule),
                before: r.before,
                after: r.after,
            })
            .collect();
    }
}

fn blocker(code: &str, record: &Dropped) -> Blocker {
    Blocker {
        code: code.to_owned(),
        path: record.file.to_string_lossy().into_owned(),
        line: record.line,
        key: slopvac_sanitize::line(&record.key),
        reason: slopvac_sanitize::line(&record.reason),
    }
}
