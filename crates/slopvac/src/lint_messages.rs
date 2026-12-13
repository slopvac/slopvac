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
        /// Why, as the engine words the git failure, with every absolute path redacted.
        reason: String,
    },
    /// `styles` in the project config lists a style that does not ship.
    #[code("unknown-style")]
    #[message("slopvac.toml: unknown style {name}; the styles that ship are: {shipped}.")]
    UnknownStyle {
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
        Self::new(error.code(), slopvac_messages::render(&error))
    }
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
    /// A read or write failed, with the system's own wording.
    #[code("lint-fix-reason-io")]
    #[text("{detail}")]
    Io {
        /// The system's description of the failure, without the path.
        detail: String,
    },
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
