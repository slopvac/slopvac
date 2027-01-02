//! `slopvac migrate`: move a 2.x project to 3.0.
//!
//! 3.0 has no compatibility mode. This crate is the only path from 2.x. It rewrites
//! configuration (comments kept), inline directive ids and steering blocks, and
//! compares findings before and after.
//!
//! The CLI crate wires [`command`] and [`run`] into the clap tree, and gives the
//! [`EngineLinter`] its config resolver through [`Configure`].
#![allow(
    clippy::expect_used,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]

mod above;
mod backup;
mod blocklist;
mod capped;
mod cli;
mod config;
mod directives;
mod guide;
mod legacy;
mod limits;
mod lint;
mod messages;
mod nesting;
mod output;
mod overlap;
mod overrides;
mod plan;
mod preserve;
mod preserve_doc;
mod provenance;
mod renames;
mod report;
mod steering;
mod symlink;
mod walk;

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use slopvac_config::Code;

use crate::messages::{MigrateMessage, MigrateText};

pub use backup::{Point, Restored, apply, apply_hooked, restore, restore_hooked};
pub use cli::{CliFailure, command, execute, print_refused, run};
pub use config::{Layers, LoadRefusal, Rewrite, migrate_config};
pub use directives::{Found, RemovedId, UnknownId, rewrite_directives};
pub use guide::{doc as guide_doc, prime_migrate};
pub use limits::Limits;
pub use lint::{
    Configure, DocumentSettings, EngineLinter, ExcludeFn, RuleLoader, SettingsOf, TermsText,
};
pub use messages::{
    cache_directory_place, config_symlink, error_entries, io_failed, phrase_entries,
    plugins_not_loaded, text_entries,
};
pub use output::{Blocker, Failure, FileAction, FileChange, Mode, Output, RuleCount};
pub use plan::{
    BACKUP_DIR, Change, ChangeKind, Plan, plan, plan_in_home, plan_with_limits, render_diff,
};
pub use renames::RenameTable;
pub use report::{Finding, Linter, NullLinter, Phase, RuleDelta, compare};
pub use steering::rewrite_steering;
pub use symlink::symlink_on_path;

/// Switches for a migration run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Reproduce the 2.x thresholds and rule levels, not the 2.x verdicts, but for the level
    /// that docs/contract/profiles.md, section 1, changes on purpose: select the
    /// `core:legacy-<profile>` style and expand the config (section 4).
    pub preserve_behavior: bool,
}

/// A 2.x setting that 3.0 cannot represent (`config-legacy-dropped`).
///
/// A run keeps a bounded number of these. When it left some out, the last record has a
/// non-zero `suppressed` count and a `reason` that states it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    /// The file that holds the setting, as the file system spells it, so that the JSON output
    /// can refuse a name that is not UTF-8. The records of one run share one copy.
    pub file: Arc<Path>,
    /// The key path, such as `vale.binary` or `overrides[0].guidance`.
    pub key: String,
    /// One-based line of the key.
    pub line: usize,
    /// Why 3.0 cannot take it.
    pub reason: String,
    /// Zero for a real setting. For the closing record of a capped list, how many settings
    /// the run left out.
    pub suppressed: usize,
    /// The text report cuts a long `file`, as it cuts the other fields of a record that a
    /// bounded list kept.
    pub(crate) cut_file_in_text: bool,
}

impl Dropped {
    /// A setting at `line` of `file`.
    #[must_use]
    pub fn new(
        file: impl Into<Arc<Path>>,
        key: impl Into<String>,
        line: usize,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            file: file.into(),
            key: key.into(),
            line,
            reason: reason.into(),
            suppressed: 0,
            cut_file_in_text: false,
        }
    }

    /// The closing record of a capped list, for `count` settings left out.
    #[must_use]
    pub fn suppression(count: usize) -> Self {
        Self {
            file: Arc::from(Path::new("")),
            key: String::new(),
            line: 0,
            reason: MigrateText::DroppedSuppressed { count }.to_string(),
            suppressed: count,
            cut_file_in_text: false,
        }
    }

    /// The setting as a notice with the `migrate-category-removed` code, for a
    /// category that 3.0 no longer has. Unlike a blocking drop, it does not stop the
    /// migration.
    #[must_use]
    pub fn category_removed_notice(&self) -> String {
        MigrateMessage::CategoryRemoved {
            setting: self.to_string(),
            tag: release_tag(),
        }
        .to_string()
    }

    /// The setting as a notice with the `migrate-rule-removed` code, for a rule that
    /// 3.0 no longer has. Unlike a blocking drop, it does not stop the migration.
    #[must_use]
    pub fn rule_removed_notice(&self) -> String {
        MigrateMessage::RuleRemoved {
            setting: self.to_string(),
            tag: release_tag(),
        }
        .to_string()
    }
}

/// The git tag of this release, for links that must match the installed version.
///
/// Not a stable API: it is public only so the integration tests can build the expected links.
#[doc(hidden)]
#[must_use]
pub fn release_tag() -> String {
    release_tag_for(env!("CARGO_PKG_VERSION"))
}

/// The git tag of a release `version`. A candidate `X.Y.Z-rc.N` is tagged `rc/vX.Y.Z-rc.N` and a
/// final `X.Y.Z` is tagged `vX.Y.Z` (`docs/release/candidates.md`).
#[must_use]
fn release_tag_for(version: &str) -> String {
    if version.contains('-') {
        format!("rc/v{version}")
    } else {
        format!("v{version}")
    }
}

#[cfg(test)]
mod release_tag_tests {
    use super::release_tag_for;
    use rstest::rstest;

    #[rstest]
    #[case::candidate("3.0.0-rc.6", "rc/v3.0.0-rc.6")]
    #[case::final_release("3.0.0", "v3.0.0")]
    fn tag_follows_the_version_shape(#[case] version: &str, #[case] tag: &str) {
        assert_eq!(release_tag_for(version), tag);
    }
}

impl fmt::Display for Dropped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The closing record of a capped list only counts the rest.
        if self.suppressed > 0 {
            return f.write_str(&self.reason);
        }
        let mut file = self.file.display().to_string();
        if self.cut_file_in_text {
            file = capped::clip(&file);
        }
        f.write_str(
            &MigrateText::DroppedAt {
                file,
                line: self.line.to_string(),
                key: self.key.clone(),
                reason: self.reason.clone(),
            }
            .to_string(),
        )
    }
}

/// What separates the records of [`Error::Dropped`] in its message: each record on its own
/// indented line.
const DROPPED_SEPARATOR: &str = "\n  ";

/// Where the TOML parser stopped in `text` and what it said, for a message: the line of
/// `span` and the parser's `message`, never a line of `text` itself.
pub(crate) fn parse_detail(
    text: &str,
    span: Option<std::ops::Range<usize>>,
    message: &str,
) -> String {
    MigrateText::ParseAtLine {
        line: span
            .map_or(1, |s| crate::config::line_of(text, s.start))
            .to_string(),
        message: message.to_owned(),
    }
    .to_string()
}

/// Failures of a migration.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Settings with no 3.0 equivalent. Nothing is written.
    #[error("{}", messages::text(self))]
    Dropped(Vec<Dropped>),
    /// The file is not valid TOML. Its code is `config-parse`.
    #[error("{}", messages::text(self))]
    Parse {
        /// The file.
        file: String,
        /// The parser message.
        message: String,
    },
    /// The config already carries `schema_version = 3`.
    #[error("{}", messages::text(self))]
    AlreadyMigrated {
        /// The file.
        file: String,
    },
    /// Two config files in one directory make the result ambiguous.
    #[error("{}", messages::text(self))]
    Conflict(String),
    /// A path would leave the project, cross a symbolic link or share its inode, or a backup
    /// is in the way or was not written by this tool.
    #[error("{}", messages::text(self))]
    Unsafe(String),
    /// A file changed after the migration computed its edits, or after it wrote them. Nothing
    /// more is written.
    #[error("{}", messages::text(self))]
    Changed(String),
    /// `--preserve-behavior` cannot decide how an override block overlaps the
    /// others, because its `files` pattern is outside the supported grammar.
    #[error("{}", messages::text(self))]
    OverrideOverlap {
        /// The file.
        file: String,
        /// One-based line of the block.
        line: usize,
        /// Index of the block in `overrides`.
        block: usize,
        /// What is wrong with the pattern.
        reason: String,
    },
    /// `--preserve-behavior` refuses a word blocklist whose 2.x levels the migrated config
    /// could not keep. Its code is `migrate-output-invalid`. Nothing is written.
    #[error("{}", messages::text(self))]
    BlocklistLayout {
        /// The file.
        file: String,
        /// One-based line of the setting that makes the layout unsupported.
        line: usize,
        /// Why the layout is refused, from the message catalog.
        reason: String,
    },
    /// `overrides` is not a list of tables, so the migration cannot rewrite it without
    /// dropping an entry. Its code is `migrate-output-invalid`. Nothing is written.
    #[error("{}", messages::text(self))]
    OverrideShape {
        /// The file.
        file: String,
        /// One-based line of the entry, or of `overrides`.
        line: usize,
        /// The first entry that is not a table, as `overrides[<i>]`, or `overrides` when
        /// the value is not a list.
        at: String,
    },
    /// The rename table is malformed.
    #[error("{}", messages::text(self))]
    RenameTable(String),
    /// The engine could not lint the project.
    #[error("{}", messages::text(self))]
    Lint(String),
    /// The engine refused its rule sets or settings. Its code is `migrate-lint-failed`.
    #[error("{}", messages::text(self))]
    LintEngine(#[source] slopvac_engine::EngineError),
    /// The engine could not lint one document. Its code is `migrate-lint-failed`.
    #[error("{}", messages::text(self))]
    LintDocument {
        /// The document, relative to the project root.
        label: String,
        /// The engine failure.
        #[source]
        source: slopvac_engine::EngineError,
    },
    /// A 3.0 config that the migration produced does not load in 3.0. Its code is
    /// `migrate-output-invalid`. Nothing is written.
    #[error("{}", messages::text(self))]
    InvalidOutput {
        /// The config the migration would write.
        file: String,
        /// What the 3.0 loader refused, with its codes.
        #[source]
        cause: LoadRefusal,
    },
    /// `--preserve-behavior` refuses a category entry that applies above a profile switch,
    /// because the migrated config would not keep the 2.x levels there. Its code is
    /// `migrate-output-invalid`. Nothing is written.
    #[error("{}", messages::text(self))]
    CategoryUnderSwitch {
        /// The file.
        file: String,
        /// One-based line of the block that authors the category entry.
        line: usize,
        /// Index in `overrides` of that block, or `None` for the top-level `categories`.
        block: Option<usize>,
        /// Index in `overrides` of the block whose profile switch the entry applies above.
        switch: usize,
    },
    /// `schema_version` is not an integer.
    #[error("{}", messages::text(self))]
    InvalidType {
        /// The file.
        file: String,
        /// One-based line of the value.
        line: usize,
        /// What is wrong.
        message: String,
    },
    /// Reading a file failed.
    #[error("{}", messages::text(self))]
    Read {
        /// The file.
        path: String,
        /// The cause.
        #[source]
        source: slopvac_fs::Error,
    },
    /// A document is larger than the document cap.
    #[error("{}", messages::text(self))]
    DocumentTooLarge {
        /// The file.
        path: String,
        /// The cap in bytes.
        cap: u64,
    },
    /// A config file is larger than the config cap.
    #[error("{}", messages::text(self))]
    ConfigTooLarge {
        /// The file.
        path: String,
        /// The cap in bytes.
        cap: u64,
    },
    /// A blocklist is larger than the terms file cap.
    #[error("{}", messages::text(self))]
    TermsFileTooLarge {
        /// The file.
        path: String,
        /// The cap in bytes.
        cap: u64,
    },
    /// A run read more files or bytes than its limits allow.
    #[error("{}", messages::text(self))]
    RunLimit {
        /// The file that crossed the limit.
        path: String,
        /// What was counted: `files` or `bytes`.
        what: &'static str,
        /// The limit.
        limit: u64,
    },
    /// A file is not valid UTF-8.
    #[error("{}", messages::text(self))]
    NotUtf8 {
        /// The file.
        path: String,
    },
    /// A filesystem operation failed.
    #[error("{}", messages::text(self))]
    Io {
        /// The path.
        path: String,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
}

impl Error {
    /// [`Self::Parse`] for `file`, whose `text` the TOML parser refused at `span` with `message`.
    ///
    /// The message is the parser's description and the line it stopped at, never the parser's
    /// rendering of the error, which quotes the offending source line (policies.md, 1.7).
    #[must_use]
    pub(crate) fn parse(
        file: &str,
        text: &str,
        span: Option<std::ops::Range<usize>>,
        message: &str,
    ) -> Self {
        Self::Parse {
            file: file.to_owned(),
            message: parse_detail(text, span, message),
        }
    }

    /// [`Self::parse`] for an error of `toml_edit`.
    #[must_use]
    pub(crate) fn toml(file: &str, text: &str, e: &toml_edit::TomlError) -> Self {
        Self::parse(file, text, e.span(), e.message())
    }
    /// The stable error code (docs/contract/policies.md, section 3.5).
    ///
    /// The four codes that `slopvac-config` publishes come from its [`Code`]; the others come
    /// from this crate's catalog.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Parse { .. } => Code::Parse.as_str(),
            Self::InvalidType { .. } => Code::InvalidType.as_str(),
            Self::DocumentTooLarge { .. } => Code::DocumentTooLarge.as_str(),
            Self::ConfigTooLarge { .. } => Code::TooLarge.as_str(),
            other => messages::of(other)
                .map_or_else(slopvac_terms::file_too_large_code, |message| message.code()),
        }
    }

    /// Show a path outside `root` as `<external>/<file name>` and one inside as
    /// relative to it, so messages never carry absolute paths (policies, 1.7).
    #[must_use]
    pub(crate) fn redacted(self, root: &std::path::Path) -> Self {
        match self {
            Self::Io { path, source } => Self::Io {
                path: shown(&path, root),
                source,
            },
            Self::DocumentTooLarge { path, cap } => Self::DocumentTooLarge {
                path: shown(&path, root),
                cap,
            },
            Self::ConfigTooLarge { path, cap } => Self::ConfigTooLarge {
                path: shown(&path, root),
                cap,
            },
            Self::TermsFileTooLarge { path, cap } => Self::TermsFileTooLarge {
                path: shown(&path, root),
                cap,
            },
            Self::RunLimit { path, what, limit } => Self::RunLimit {
                path: if what == "files" {
                    shown_entry(&path, root)
                } else {
                    shown(&path, root)
                },
                what,
                limit,
            },
            Self::NotUtf8 { path } => Self::NotUtf8 {
                path: shown(&path, root),
            },
            Self::Read { path, source } => Self::Read {
                path: shown(&path, root),
                source,
            },
            other => other,
        }
    }

    /// The same failure, reported for `shown`, a path as the caller can open it (absolute,
    /// or relative to the working directory), so redaction classifies it against the root.
    pub(crate) fn at(self, shown: &std::path::Path) -> Self {
        self.labelled(ambient(shown))
    }

    /// The same failure, reported for `label`, which shows as it is: a name that is already
    /// safe to show, such as a URL with its credentials redacted.
    pub(crate) fn labelled(self, label: String) -> Self {
        let path = label;
        match self {
            Self::DocumentTooLarge { cap, .. } => Self::DocumentTooLarge { path, cap },
            Self::ConfigTooLarge { cap, .. } => Self::ConfigTooLarge { path, cap },
            Self::TermsFileTooLarge { cap, .. } => Self::TermsFileTooLarge { path, cap },
            Self::RunLimit { what, limit, .. } => Self::RunLimit { path, what, limit },
            Self::NotUtf8 { .. } => Self::NotUtf8 { path },
            Self::Read { source, .. } => Self::Read { path, source },
            Self::Io { source, .. } => Self::Io { path, source },
            other => other,
        }
    }

    pub(crate) fn read(path: &std::path::Path, source: slopvac_fs::Error) -> Self {
        Self::Read {
            path: ambient(path),
            source,
        }
    }

    /// A failure on the file system at `path`, which may be relative to the working directory.
    pub(crate) fn io(path: &std::path::Path, source: std::io::Error) -> Self {
        Self::Io {
            path: ambient(path),
            source,
        }
    }

    /// A failure at `label`, a path relative to the project root such as
    /// `.slopvac/migrate-backup`. The label shows as it is.
    pub(crate) fn io_in(label: &std::path::Path, source: std::io::Error) -> Self {
        Self::Io {
            path: label.display().to_string(),
            source,
        }
    }
}

/// A filesystem path as an error carries it: absolute, resolved against the working directory.
/// A relative string in an [`Error`] is therefore always a project-relative label (see
/// [`Error::io_in`]); the path of a real file never is. Fails closed, to a path outside every
/// project, when the working directory cannot be read.
pub(crate) fn ambient(path: &std::path::Path) -> String {
    match std::path::absolute(path) {
        Ok(absolute) => absolute.display().to_string(),
        Err(_) => std::path::Path::new("/")
            .join(path.file_name().unwrap_or_default())
            .display()
            .to_string(),
    }
}

/// A path as the message shows it. A relative string is a project-relative label and shows as
/// it is, unless it climbs out with `..`. An absolute path is classified against the absolute
/// `root` by where both really are, and shows relative to the root or as
/// `<external>/<file name>`.
fn shown(path: &str, root: &std::path::Path) -> String {
    let p = std::path::Path::new(path);
    if p.is_relative() {
        let climbs = p
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir));
        return if climbs || p.as_os_str().is_empty() {
            slopvac_fs::display_external(p)
        } else {
            path.to_owned()
        };
    }
    match std::path::absolute(root) {
        Ok(root) => slopvac_fs::display_physical(p, &root),
        Err(_) => slopvac_fs::display_external(p),
    }
}

/// A directory entry as the message shows it. Only the parent is resolved, so a symlink entry
/// keeps the name it was walked under instead of showing its target.
fn shown_entry(path: &str, root: &std::path::Path) -> String {
    let p = std::path::Path::new(path);
    let (Some(parent), Some(name)) = (p.parent(), p.file_name()) else {
        return shown(path, root);
    };
    if p.is_relative() {
        return shown(path, root);
    }
    let parent = shown(&parent.display().to_string(), root);
    let name = name.to_string_lossy();
    if parent == "." {
        name.into_owned()
    } else if parent.starts_with("<external>") {
        format!("<external>/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

#[cfg(test)]
mod redaction_tests {
    use std::path::Path;

    use rstest::rstest;

    use super::Error;

    #[rstest]
    #[case::backup_directory(".slopvac/migrate-backup", ".slopvac/migrate-backup")]
    #[case::nested_label("a/b.md", "a/b.md")]
    #[case::inside_root("/proj/a/b.md", "a/b.md")]
    #[case::root_itself("/proj", ".")]
    #[case::outside_root("/other/b.md", "<external>/b.md")]
    #[case::label_above_root("../b.md", "<external>/b.md")]
    #[case::absolute_climbing_out("/proj/../other/b.md", "<external>/b.md")]
    #[case::absolute_climbing_to_sibling("/proj/../proj2/b.md", "<external>/b.md")]
    fn a_path_shows_relative_to_the_project_root(#[case] given: &str, #[case] want: &str) {
        let error = Error::io_in(Path::new(given), std::io::Error::other("boom"))
            .redacted(Path::new("/proj"));
        let Error::Io { path, .. } = error else {
            unreachable!("redaction keeps the variant")
        };
        assert_eq!(path, want);
    }

    #[test]
    fn a_relative_ambient_path_outside_the_project_shows_as_external() {
        // Relative to the working directory, not to the project.
        let cwd = std::env::current_dir().expect("cwd");
        let error = Error::io(Path::new("cache/records/x"), std::io::Error::other("boom"))
            .redacted(&cwd.join("elsewhere"));
        let Error::Io { path, .. } = error else {
            unreachable!("redaction keeps the variant")
        };
        assert_eq!(path, "<external>/x");
    }

    #[test]
    fn a_relative_ambient_path_inside_the_project_shows_relative_to_it() {
        let cwd = std::env::current_dir().expect("cwd");
        let error = Error::io(Path::new("sub/x"), std::io::Error::other("boom")).redacted(&cwd);
        let Error::Io { path, .. } = error else {
            unreachable!("redaction keeps the variant")
        };
        assert_eq!(path, "sub/x");
    }

    /// The entry that crossed the entry budget, redacted for a project at `root`.
    fn crossing_entry(root: &Path, max_files: usize) -> String {
        use crate::capped::{Capped, Listed};
        use crate::limits::{Budget, Limits};

        let mut budget = Budget::new(Limits::new(max_files, u64::MAX));
        let error = crate::walk::discover(root, &mut budget, &mut Capped::new(Listed::Warnings))
            .expect_err("the walk crosses the limit");
        error.redacted(root).to_string()
    }

    #[cfg(unix)]
    #[test]
    fn the_entry_limit_names_a_symlink_entry_not_its_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("real.md"), "x\n").expect("write");
        std::fs::create_dir(dir.path().join("a")).expect("mkdir");
        std::os::unix::fs::symlink("../real.md", dir.path().join("a/alias.md")).expect("link");
        // `a` and `real.md` are charged first, so `a/alias.md` crosses the limit.
        let text = crossing_entry(dir.path(), 2);
        assert!(text.starts_with("a/alias.md: run limit"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn the_entry_limit_names_a_symlink_entry_that_points_outside_the_project() {
        let dir = tempfile::tempdir().expect("tempdir");
        let proj = dir.path().join("proj");
        std::fs::create_dir(&proj).expect("mkdir");
        std::fs::write(dir.path().join("outside.md"), "x\n").expect("write");
        std::os::unix::fs::symlink("../outside.md", proj.join("alias.md")).expect("link");
        let text = crossing_entry(&proj, 0);
        assert!(text.starts_with("alias.md: run limit"), "{text}");
    }
}
