//! The `slopvac lint` option errors, as a message catalog.

use slopvac_messages::Catalog;

/// Why `slopvac lint` refused its options.
#[derive(Debug, Catalog)]
pub enum LintOptionError {
    /// `--explain-config` was given with a format other than `text` or `json`.
    #[code("explain-config-format-unsupported")]
    #[message("`--explain-config` prints `text` or `json` only; remove `{flag}`.")]
    ExplainConfigFormat {
        /// The option as the user wrote it: `--format sarif` or the shorthand `--sarif`.
        flag: String,
    },
    /// `--dry-run` was given without `--fix`.
    #[code("dry-run-needs-fix")]
    #[message("`--dry-run` previews the changes of `--fix`; add `--fix`.")]
    DryRunNeedsFix,
    /// `--dry-run` was given with a format that is not text-shaped.
    #[code("dry-run-format-unsupported")]
    #[message(
        "`--dry-run` prints a diff, so it works with `text`, `pretty` and `full` only; remove `{flag}`."
    )]
    DryRunFormat {
        /// The option as the user wrote it: `--format sarif` or the shorthand `--sarif`.
        flag: String,
    },
    /// `--dry-run` was given with `--out` or `--open`: a preview writes no file.
    #[code("dry-run-out-unsupported")]
    #[message("`--dry-run` prints a diff and writes no file; remove `{option}`.")]
    DryRunOut {
        /// The destination option: `--out` or `--open`.
        option: String,
    },
    /// `--explain-config` was given with an option it would ignore.
    #[code("explain-config-option-unsupported")]
    #[message("`--explain-config` cannot be used with `{option}`; remove it.")]
    ExplainConfigOption {
        /// The option as written, one of a fixed list of flag names.
        option: String,
    },
    /// `--diff-base` or `--diff-working-tree` could not determine the changed lines, so the run
    /// lints nothing.
    #[code("diff-scope-failed")]
    #[message("cannot determine the changed lines: {reason}")]
    DiffScopeFailed {
        /// Why, as a [`DiffScopeReason`] words it.
        reason: String,
    },
    /// `styles` in the project config lists a style that does not ship.
    #[code("unknown-style")]
    #[message("{location}: unknown style {name}; the styles that ship are: {shipped}.")]
    UnknownStyle {
        /// The `styles` setting that won, as the report shows the config file:
        /// `<layer> <file>:<line>:<column>`.
        location: String,
        /// The listed name, quoted.
        name: String,
        /// The names of the shipped styles, comma separated.
        shipped: String,
    },
    /// A `categories` key in a config layer names no category that any plugin ships.
    #[code("config-unknown-category")]
    #[message("{location}: unknown category {category}; use a category from `slopvac rules`")]
    UnknownCategory {
        /// Where the key is, as the report shows the config file: `<layer> <file>:<line>:<column>`.
        location: String,
        /// The key as written, quoted.
        category: String,
    },
    /// A `rule_thresholds` key in a config layer names a rule that measures no metric, so the
    /// rule has no threshold to set.
    #[code("config-rule-threshold-not-metric")]
    #[message(
        "{location}: {rule} is not a metric rule, so `rule_thresholds` cannot set its threshold; remove the key"
    )]
    RuleThresholdNotMetric {
        /// Where the key is, as the report shows the config file: `<layer> <file>:<line>:<column>`.
        location: String,
        /// The key as written, quoted.
        rule: String,
    },
    /// A bare category name that more than one plugin ships.
    #[code("ambiguous-category")]
    #[message(
        "The category name {name} is ambiguous: {candidates} all match. Write `<plugin>:<category>`."
    )]
    AmbiguousCategory {
        /// The name as written, quoted.
        name: String,
        /// The qualified names it could mean, comma separated.
        candidates: String,
    },
    /// A bare rule id that more than one plugin ships.
    #[code("ambiguous-rule")]
    #[message("The rule id {name} is ambiguous: {candidates} all match. Write `<plugin>:<rule>`.")]
    AmbiguousRule {
        /// The id as written, quoted.
        name: String,
        /// The qualified ids it could mean, comma separated.
        candidates: String,
    },
}

impl From<LintOptionError> for crate::errors::CliError {
    /// The code and the text both come from the catalog entry.
    fn from(error: LintOptionError) -> Self {
        Self::from_catalog(&error)
    }
}

/// Why a changed-line scope could not be used, as the `reason` of
/// [`LintOptionError::DiffScopeFailed`]. The texts are fixed: none carries the revision, a
/// path or the words of git, which can hold any of them.
#[derive(Debug, Catalog)]
pub enum DiffScopeReason {
    /// The `git` program did not start.
    #[code("diff-scope-reason-git-missing")]
    #[text("git did not start")]
    GitMissing,
    /// The working directory is not in a work tree.
    #[code("diff-scope-reason-not-repository")]
    #[text("the working directory is not inside a Git repository")]
    NotRepository,
    /// The base revision does not name a commit.
    #[code("diff-scope-reason-invalid-base")]
    #[text("the base revision does not name a commit")]
    InvalidBase,
    /// Git failed.
    #[code("diff-scope-reason-git-failed")]
    #[text("git failed")]
    GitFailed,
    /// Git printed a diff that slopvac does not read.
    #[code("diff-scope-reason-unreadable-diff")]
    #[text("git printed a diff that slopvac cannot read")]
    UnreadableDiff,
    /// Git lacks an object it needs.
    #[code("diff-scope-reason-object-missing")]
    #[text("git lacks an object it needs; fetch it and run again")]
    ObjectMissing,
    /// Git printed more than the output cap.
    #[code("diff-scope-reason-output-limit")]
    #[text("git printed more than the output limit")]
    OutputLimit,
    /// Git ran past the deadline.
    #[code("diff-scope-reason-timeout")]
    #[text("git ran past its time limit")]
    TimedOut,
    /// Git named a path outside the repository.
    #[code("diff-scope-reason-path-escape")]
    #[text("git named a path outside the repository")]
    PathEscape,
    /// Git named a changed file that slopvac cannot read.
    #[code("diff-scope-reason-changed-file")]
    #[text("git named a changed file that slopvac cannot read")]
    ChangedFile,
    /// `--fix` with `--diff-base` found a changed file with edits that are not committed.
    #[code("diff-scope-reason-uncommitted")]
    #[text("{shown} has uncommitted changes; commit them or use --diff-working-tree")]
    Uncommitted {
        /// The file as shown in a report, redacted.
        shown: String,
    },
    /// `--fix` with `--diff-base` found a changed file whose index entry hides edits from git.
    #[code("diff-scope-reason-index-flagged")]
    #[text(
        "{shown} is marked assume-unchanged or skip-worktree in the index, and these index flags can hide unstaged edits from git; clearing the flag with `git update-index --no-assume-unchanged <path>` or `git update-index --no-skip-worktree <path>` is required before you retry base-scoped fixing"
    )]
    IndexFlagged {
        /// The file as shown in a report, redacted.
        shown: String,
    },
}

/// What `slopvac lint --fix` says about a file it did not fix.
#[derive(Debug, Catalog)]
pub enum LintFixMessage {
    /// The engine refused to write the file. The run records the refusal's own code.
    #[code("fix-refused")]
    #[text("{shown}: not fixed ({reason})")]
    Refused {
        /// The path as shown in the report.
        shown: String,
        /// The refusal code from the engine, one of a fixed list.
        reason: String,
    },
    /// The fix failed for a reason other than a lint error or a refusal.
    #[code("fix-failed")]
    #[message("{shown}: not fixed: {reason}")]
    Failed {
        /// The path as shown in the report.
        shown: String,
        /// What went wrong, without the path.
        reason: String,
    },
}

/// Why `slopvac lint --fix` could not fix a file, as the `reason` of [`LintFixMessage::Failed`].
#[derive(Debug, Catalog)]
pub enum LintFixReason {
    /// The file is not UTF-8.
    #[code("lint-fix-reason-not-utf8")]
    #[text("not valid UTF-8")]
    NotUtf8,
    /// The check for an access control list could not run.
    #[code("lint-fix-reason-acl-check")]
    #[text("the access control list check failed")]
    AclCheck,
    /// The project root was replaced while the run opened it.
    #[code("lint-fix-reason-root-changed")]
    #[text("the project root was replaced while it was opened")]
    RootChanged,
    /// Linting the file failed, so no fix was taken.
    #[code("lint-fix-reason-lint")]
    #[text("linting the file failed")]
    Lint,
    /// The file did not parse.
    #[code("lint-fix-reason-parse")]
    #[text("the file did not parse")]
    Parse,
    /// The reStructuredText converter could not read the file.
    #[code("lint-fix-reason-rst")]
    #[text("the reStructuredText converter could not read the file")]
    Rst,
    /// The accepted edits did not apply, which is a defect in slopvac.
    #[code("lint-fix-reason-edit")]
    #[text("the accepted edits did not apply, which is a defect in slopvac")]
    Edit,
    /// A cause of failure with no reason text of its own.
    #[code("lint-fix-reason-other")]
    #[text("the fix failed")]
    Other,
    /// A read or write failed. The detail names only the kind of the error, such as
    /// `permission denied`, never the system's own text, which can hold a path.
    #[code("lint-fix-reason-io")]
    #[text("{detail}")]
    Io {
        /// The kind of the failure, without the path.
        detail: String,
    },
}

/// Why the language server could not lint a document under its config, as the `reason` of
/// its `lsp-lint-incomplete` notice.
#[derive(Debug, Catalog)]
pub enum LspLintReason {
    /// A file that the catalogue of the config read changed while that catalogue was built,
    /// and again while it was built a second time, so neither build matches the disk.
    #[code("lsp-rules-inputs-changed")]
    #[text("the config or the per-user plugin state changed while its rules loaded")]
    InputsChanged,
}

/// Why the settings of a document were refused.
#[derive(Debug, Catalog)]
pub enum LintSettingsText {
    /// The `genre` key names no genre the registry holds. The text names where the key is,
    /// never the value, which is document or config text.
    #[code("lint-genre-unregistered")]
    #[text("{location}: `genre` names no registered genre")]
    GenreUnregistered {
        /// Where the key is: `<file>:<line>:<column>`.
        location: String,
    },
    /// [`LintSettingsText::GenreUnregistered`] for a value that no file holds.
    #[code("lint-genre-unregistered-unplaced")]
    #[text("`genre` names no registered genre")]
    GenreUnregisteredUnplaced,
    /// A value that the settings builder takes from a config that passed its checks was refused.
    /// No such value can fail, so this code marks a defect in slopvac.
    #[code("settings-invalid")]
    #[message("{what}: {detail}")]
    SettingsInvalid {
        /// The step that failed, one of a fixed list of names.
        what: String,
        /// The library's own error text for a fixed or registered identifier.
        detail: String,
    },
}
