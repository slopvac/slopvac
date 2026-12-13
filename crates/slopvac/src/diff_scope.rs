//! The changed-line scope of `lint --diff-base` and `lint --diff-working-tree`.
//!
//! The command resolves the scope once, before any file is read, with
//! [`slopvac_engine::diff_scope::changed_lines`]. A failure there refuses the whole run with
//! `diff-scope-failed`, because a partial scope would report a pass over lines it never
//! checked.
//!
//! The lint then narrows its targets: a target with no changed line is left out silently, as
//! in 2.x, and so is a target outside the git work tree. Each remaining target keeps its
//! changed lines. The engine drops the findings outside them before it scores the document,
//! and `--fix` writes only the edits whose every line is changed.
//!
//! A target is looked up by the path discovery resolved it to. A named symlink therefore
//! gets the changed lines of the file it points to. A lookup that the engine refuses (the
//! path git reported is a symlink or no longer a regular file, or the file is over the size
//! cap) skips that target and makes the run incomplete. Other targets are still reported.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use clap::ArgMatches;
use slopvac_engine::Input;
use slopvac_engine::diff_scope::{ChangedLines, DiffError, DiffScope, changed_lines};
use slopvac_messages::Catalog;

use crate::cli_messages::IoMessage;
use crate::engine::LintRequest;
use crate::errors::CliError;
use crate::lint_messages::{DiffScopeReason, LintOptionError};
use crate::redact;

/// The changed lines a lint run is scoped to, resolved once before any file is read.
#[derive(Debug, Clone)]
pub struct Scope {
    changed: ChangedLines,
}

/// The scope the command line asks for, resolved from the working directory `root`.
///
/// `None` when neither flag is given. clap refuses both flags together.
pub(crate) fn resolve(m: &ArgMatches, root: &Path) -> Result<Option<Scope>, CliError> {
    let scope = if let Some(base) = m.get_one::<String>("diff-base") {
        DiffScope::Base(base.clone())
    } else if m.get_flag("diff-working-tree") {
        DiffScope::WorkingTree
    } else {
        return Ok(None);
    };
    match changed_lines(root, &scope) {
        Ok(changed) => {
            if matches!(scope, DiffScope::Base(_)) && m.get_flag("fix") {
                refuse_uncommitted(&changed, root, &named_targets(m, root))?;
            }
            tracing::debug!(files = changed.files().len(), "changed-line scope");
            Ok(Some(Scope { changed }))
        }
        Err(err) => {
            // The git text can name paths and the revision, so the log keeps neither.
            tracing::debug!("changed-line scope failed");
            Err(run_failure(&err))
        }
    }
}

/// The `diff-scope-failed` refusal of a scope that could not be resolved. The reason is a
/// fixed text for the kind of failure: it holds neither the revision, nor a path, nor the
/// words of git (policies.md, section 1.7).
fn run_failure(err: &DiffError) -> CliError {
    refusal(&reason_of(err))
}

/// The `diff-scope-failed` refusal for `reason`, escaped for the terminal.
fn refusal(reason: &DiffScopeReason) -> CliError {
    let failure = LintOptionError::DiffScopeFailed {
        reason: slopvac_messages::render(reason),
    };
    CliError::escaping(failure.code(), &slopvac_messages::render(&failure))
}

/// The fixed reason for the kind of `err`.
fn reason_of(err: &DiffError) -> DiffScopeReason {
    match err {
        DiffError::Spawn(_) => DiffScopeReason::GitMissing,
        DiffError::NotRepository(_) => DiffScopeReason::NotRepository,
        DiffError::InvalidBase(_) => DiffScopeReason::InvalidBase,
        DiffError::Git(_) => DiffScopeReason::GitFailed,
        DiffError::Malformed(_) => DiffScopeReason::UnreadableDiff,
        DiffError::MissingObject(_) => DiffScopeReason::ObjectMissing,
        DiffError::OutputTooLarge(_) => DiffScopeReason::OutputLimit,
        DiffError::TimedOut(_) => DiffScopeReason::TimedOut,
        DiffError::Escape(_) => DiffScopeReason::PathEscape,
        DiffError::FileTooLarge { .. } | DiffError::NotRegularFile(_) | DiffError::Symlink(_) => {
            DiffScopeReason::ChangedFile
        }
    }
}

/// The paths under which discovery can lint a file for the targets of the command line.
///
/// A target that resolves is its canonical path. One that does not (a glob that discovery
/// expands) is its literal directory prefix before the first glob character, or the root when
/// there is none. That over-approximates what the glob matches, so the guard may refuse a
/// file the glob would not have linted, but never misses one. A literal target that names
/// nothing is dropped, and discovery reports it later.
fn named_targets(m: &ArgMatches, root: &Path) -> Vec<PathBuf> {
    m.get_many::<PathBuf>("targets")
        .into_iter()
        .flatten()
        .filter_map(|target| {
            let joined = root.join(target);
            if let Ok(canonical) = std::fs::canonicalize(&joined) {
                return Some(canonical);
            }
            let prefix = glob_prefix(target)?;
            std::fs::canonicalize(root.join(prefix))
                .ok()
                .or_else(|| std::fs::canonicalize(root).ok())
        })
        .collect()
}

/// The leading components of `target` that hold no glob character, or `None` when no
/// component does (so the target is a plain path, not a pattern).
fn glob_prefix(target: &Path) -> Option<PathBuf> {
    let is_glob = |text: &str| text.contains(['*', '?', '[', '{']);
    let mut prefix = PathBuf::new();
    let mut globbed = false;
    for component in target.components() {
        if is_glob(&component.as_os_str().to_string_lossy()) {
            globbed = true;
            break;
        }
        prefix.push(component);
    }
    globbed.then_some(prefix)
}

/// Refuse `--fix` with `--diff-base` when a changed file under one of `targets` has edits that
/// are not committed.
///
/// The base scope names lines of the committed file, and the fixer edits the file on disk, so
/// an uncommitted edit could move a changed line under a fix that was meant for another one.
fn refuse_uncommitted(
    changed: &ChangedLines,
    root: &Path,
    targets: &[PathBuf],
) -> Result<(), CliError> {
    let files = changed.uncommitted().map_err(|err| run_failure(&err))?;
    let target_file = files.iter().find(|file| {
        let file = std::fs::canonicalize(file).unwrap_or_else(|_| (*file).clone());
        targets.iter().any(|target| file.starts_with(target))
    });
    match target_file {
        Some(file) => Err(refusal(&DiffScopeReason::Uncommitted {
            shown: redact::shown_path(file, root),
        })),
        None => Ok(()),
    }
}

/// The code and message of a target whose changed lines could not be read, shown as `shown`.
///
/// An oversized file is `document-too-large`, as for the ordinary read. A symlink or a file
/// that is no longer regular is `input-unreadable` (policies.md, section 1.9).
fn file_failure(err: &DiffError, shown: &str, root: &Path) -> (&'static str, String) {
    if let DiffError::FileTooLarge { limit, .. } = err {
        let message = slopvac_config::document_size_message(shown.to_owned(), *limit);
        return (message.code(), slopvac_messages::render(&message));
    }
    let refusal = IoMessage::InputUnreadable {
        detail: redact::redact_absolute(&err.to_string(), root),
    };
    (refusal.code(), refusal.text())
}

/// Whether the target at `path` stays in the run: always without a scope, and with one only
/// when git reports a changed line for it. A target with none, or outside the work tree, is
/// left out before it is read, so an unchanged oversized file raises no refusal. A lookup
/// that fails (a changed symlink) keeps the target, and [`ItemRanges::narrow`] records the
/// failure for it. The check reads no file.
pub(crate) fn in_scope(request: &LintRequest, path: &Path) -> bool {
    request
        .diff_scope
        .as_ref()
        .is_none_or(|scope| scope.changed.is_changed(path).unwrap_or(true))
}

/// The changed lines of each lint target of a run, by the index of the target.
#[derive(Debug, Default)]
pub(crate) struct ItemRanges {
    /// The changed lines, as findings number them. `None` for a run without a scope.
    lines: Vec<Option<Vec<RangeInclusive<u32>>>>,
    /// The same lines as `--fix` takes them.
    fix: Vec<Option<Vec<RangeInclusive<usize>>>>,
}

impl ItemRanges {
    /// Narrow `items` to the targets the scope of `request` changed, and keep their changed
    /// lines in the order of the items that are left.
    ///
    /// `key` gives the resolved path of an item and its name as shown, and `skip` records a
    /// target whose changed lines could not be read. A run without a scope keeps every item.
    /// An item without a path is standard input, which refuses a scope before this runs, so
    /// it is kept unscoped.
    pub(crate) fn narrow<T>(
        request: &LintRequest,
        items: &mut Vec<T>,
        key: impl Fn(&T) -> (Option<&Path>, &str),
        mut skip: impl FnMut(&'static str, &str, String),
    ) -> Self {
        let Some(scope) = &request.diff_scope else {
            return Self::default();
        };
        let before = items.len();
        let mut lines = Vec::with_capacity(before);
        items.retain(|item| {
            let (path, shown) = key(item);
            let Some(path) = path else {
                lines.push(None);
                return true;
            };
            match scope.changed.ranges_for(path) {
                Ok(ranges) if ranges.is_empty() => false,
                Ok(ranges) => {
                    lines.push(Some(ranges));
                    true
                }
                Err(err) => {
                    let (code, message) = file_failure(&err, shown, &request.root);
                    skip(code, shown, message);
                    false
                }
            }
        });
        tracing::debug!(
            targets = before,
            changed = items.len(),
            "narrowed to changed targets"
        );
        let fix = lines
            .iter()
            .map(|ranges| ranges.as_deref().map(fix_ranges))
            .collect();
        Self { lines, fix }
    }

    /// `input` scoped to the changed lines of the item at `index`, or as it is when the run
    /// has no scope.
    pub(crate) fn scoped<'a>(&'a self, index: usize, input: Input<'a>) -> Input<'a> {
        match self.lines.get(index).and_then(Option::as_deref) {
            Some(ranges) => input.with_changed_lines(ranges),
            None => input,
        }
    }

    /// The changed lines of the item at `index`, as `--fix` takes them. `None` when the run
    /// has no scope, so every safe edit is written.
    pub(crate) fn fix_lines(&self, index: usize) -> Option<&[RangeInclusive<usize>]> {
        self.fix.get(index).and_then(Option::as_deref)
    }
}

/// `ranges` in the `usize` lines that `fix_file_in` takes.
fn fix_ranges(ranges: &[RangeInclusive<u32>]) -> Vec<RangeInclusive<usize>> {
    // `u32` fits `usize` on every target slopvac builds for (32 and 64 bits), so the
    // fallback never runs. If it did, `usize::MAX` keeps a whole-file end at the end.
    let widen = |line: u32| usize::try_from(line).unwrap_or(usize::MAX);
    ranges
        .iter()
        .map(|range| widen(*range.start())..=widen(*range.end()))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn root() -> PathBuf {
        std::env::current_dir().expect("the working directory")
    }

    #[test]
    fn an_oversized_changed_file_is_document_too_large_under_its_shown_name() {
        let root = root();
        let err = DiffError::FileTooLarge {
            path: root.join("docs").join("a.md"),
            limit: 16,
        };
        let (code, message) = file_failure(&err, "docs/a.md", &root);
        assert_eq!(code, "document-too-large");
        assert_eq!(message, "docs/a.md is larger than 16 bytes");
    }

    #[test]
    fn a_symlink_or_special_file_is_input_unreadable_with_the_path_redacted() {
        let root = root();
        for err in [
            DiffError::Symlink(root.join("a.md")),
            DiffError::NotRegularFile(root.join("a.md")),
            DiffError::Symlink(PathBuf::from("/elsewhere/secret/a.md")),
        ] {
            let (code, message) = file_failure(&err, "a.md", &root);
            assert_eq!(code, "input-unreadable", "{err:?}");
            assert!(message.ends_with(": a.md") || message.ends_with(": <external>/a.md"));
            assert!(!message.contains(&*root.to_string_lossy()), "{message}");
            assert!(!message.contains("secret"), "{message}");
        }
    }

    #[test]
    fn a_failed_scope_is_diff_scope_failed_with_a_fixed_reason() {
        let root = root();
        for err in [
            DiffError::InvalidBase(format!("{}/secret\u{1b}[31m", root.display())),
            DiffError::InvalidBase("C:\\x\\y".to_owned()),
            DiffError::Git(format!("fatal: cannot read {}/.git/config", root.display())),
            DiffError::NotRepository(format!("fatal: {}", root.display())),
        ] {
            let text = run_failure(&err).to_string();
            assert!(
                text.starts_with("error[diff-scope-failed]: cannot determine the changed lines: "),
                "{text}"
            );
            assert!(!text.contains(&*root.to_string_lossy()), "{text}");
            assert!(!text.contains("secret") && !text.contains("C:"), "{text}");
            assert!(!text.contains('\u{1b}'), "{text}");
        }
    }

    #[test]
    fn fix_ranges_keep_each_range_and_a_whole_file_end() {
        assert_eq!(
            fix_ranges(&[2..=3, 7..=u32::MAX]),
            [2..=3, 7..=u32::MAX as usize]
        );
    }
}
