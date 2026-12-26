//! The `slopvac migrate` command.

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use slopvac_sanitize as sanitize;

use crate::backup::{apply, restore};
use crate::messages::{MigratePhrase, MigrateText};
use crate::output::{Mode, Output};
use crate::plan::{BACKUP_DIR, Plan, plan, render_diff};
use crate::{Error, Linter, Options, Phase, RenameTable, RuleDelta, compare};

/// The clap definition of `slopvac migrate`.
#[must_use]
pub fn command() -> Command {
    Command::new("migrate")
        .about(MigratePhrase::HelpAbout.as_static())
        .long_about(MigratePhrase::HelpLongAbout.as_static())
        .arg(
            Arg::new("path")
                .help(MigratePhrase::HelpPath.as_static())
                .default_value(".")
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(
            Arg::new("write")
                .long("write")
                .action(ArgAction::SetTrue)
                .help(MigratePhrase::HelpWrite.as_static()),
        )
        .arg(
            Arg::new("format")
                .long("format")
                .value_name("FORMAT")
                .value_parser(["text", "json"])
                .default_value("text")
                .help(MigratePhrase::HelpFormat.as_static()),
        )
        .arg(
            Arg::new("preserve-behavior")
                .long("preserve-behavior")
                .action(ArgAction::SetTrue)
                .help(MigratePhrase::HelpPreserveBehavior.as_static()),
        )
        .arg(
            Arg::new("restore")
                .long("restore")
                .action(ArgAction::SetTrue)
                .conflicts_with_all(["write", "preserve-behavior"])
                .help(MigratePhrase::HelpRestore.as_static()),
        )
        .arg(
            Arg::new("force")
                .long("force")
                .action(ArgAction::SetTrue)
                .requires("restore")
                .help(MigratePhrase::HelpForce.as_static()),
        )
}

/// Run `slopvac migrate`. `steering` is the 3.0 managed block from `slopvac setup`.
/// `state` is the per-user cache directory, where `--write` records the backup that
/// `--restore` accepts. Writes to `out` and `err`; returns the exit code:
/// 0 done or nothing to do, 2 incomplete (a setting 3.0 cannot represent, or any
/// other failure).
pub fn run(
    matches: &ArgMatches,
    linter: &dyn Linter,
    steering: &str,
    state: &Path,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    match execute(matches, linter, steering, state, out) {
        Ok(()) => 0,
        Err(e) => {
            // A failed write to `err` has nowhere to be reported; the exit code still says 2.
            let _ = writeln!(err, "error[{}]: {e}", e.code());
            2
        }
    }
}

// TODO(slopvac-8l4.12.42): sanitize at the binary boundary and delete this wrapper. Until
// then it escapes once, here, so the binary can print the message as it is.
/// The failure of [`execute`], for the CLI to print.
///
/// Its `Display` is the error message escaped for a terminal, one line per record: a list of
/// dropped settings keeps one line per setting, and every other message is one line.
/// [`source`](std::error::Error::source) is the raw [`Error`], which library callers should
/// match on.
#[derive(Debug)]
pub struct CliFailure {
    code: &'static str,
    source: Error,
}

impl CliFailure {
    /// The stable error code of the failure.
    #[must_use]
    pub fn code(&self) -> &'static str {
        self.code
    }
}

impl std::fmt::Display for CliFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Each record keeps the line the error gives it, and nothing inside a record can
        // start another: `line` escapes newline and tab as well.
        match &self.source {
            Error::Dropped(records) => {
                let lines: Vec<String> = records
                    .iter()
                    .map(|r| sanitize::line(&r.to_string()))
                    .collect();
                f.write_str(&lines.join(crate::DROPPED_SEPARATOR))
            }
            other => f.write_str(&sanitize::line(&other.to_string())),
        }
    }
}

impl std::error::Error for CliFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Run `slopvac migrate` and return the failure for the caller to print. Paths in the
/// failure are relative to the project root. `state` is as for [`run`].
///
/// # Errors
/// A [`CliFailure`] holding the [`Error`] that stopped the run.
pub fn execute(
    matches: &ArgMatches,
    linter: &dyn Linter,
    steering: &str,
    state: &Path,
    out: &mut dyn Write,
) -> Result<(), CliFailure> {
    let root = matches
        .get_one::<PathBuf>("path")
        .cloned()
        .unwrap_or_else(|| PathBuf::from("."));
    let result = if is_json(matches) {
        execute_json(matches, linter, steering, state, out, &root)
    } else {
        execute_in(matches, linter, steering, state, out, &root)
    };
    result
        .map_err(|e| e.redacted(&root))
        .map_err(|source| CliFailure {
            code: source.code(),
            source,
        })
}

fn execute_in(
    matches: &ArgMatches,
    linter: &dyn Linter,
    steering: &str,
    state: &Path,
    out: &mut dyn Write,
    root: &Path,
) -> Result<(), Error> {
    let root = root.to_owned();
    let io = |e: std::io::Error| Error::io(&root, e);
    if matches.get_flag("restore") {
        let done = restore(&root, state, matches.get_flag("force"))?;
        for kept in &done.kept {
            let text = MigrateText::OutKept {
                path: sanitize::line(&kept.display().to_string()),
            };
            writeln!(out, "{text}").map_err(io)?;
        }
        let text = MigrateText::OutRestored {
            count: done.restored,
        };
        writeln!(out, "{text}").map_err(io)?;
        return Ok(());
    }
    let options = Options {
        preserve_behavior: matches.get_flag("preserve-behavior"),
    };
    let renames = RenameTable::bundled();
    let plan = plan(&root, &renames, options, steering)?;
    for warning in &plan.warnings {
        let text = MigrateText::OutWarning {
            message: sanitize::line(warning),
        };
        writeln!(out, "{text}").map_err(io)?;
    }
    if plan.is_empty() {
        writeln!(out, "{}", MigratePhrase::OutNothing.as_static()).map_err(io)?;
        return Ok(());
    }
    write!(out, "{}", sanitize::terminal(&render_diff(&plan))).map_err(io)?;
    for note in &plan.notes {
        let text = MigrateText::OutNote {
            message: sanitize::line(note),
        };
        writeln!(out, "{text}").map_err(io)?;
    }
    let rows = compared_rows(linter, &root, &plan, &renames)?;
    let changed: Vec<_> = rows.iter().filter(|r| r.changed()).collect();
    if !changed.is_empty() {
        writeln!(out, "{}", MigratePhrase::OutByRule.as_static()).map_err(io)?;
        for r in &changed {
            writeln!(
                out,
                "  {}: {} -> {}",
                sanitize::line(&r.rule),
                r.before,
                r.after
            )
            .map_err(io)?;
        }
    }
    // A config whose 2.x settings the before side could not reproduce leaves the comparison
    // incomplete, so the report never claims that nothing changed.
    if !plan.approximate.is_empty() {
        let text = MigrateText::OutIncomplete {
            configs: sanitize::line(&plan.approximate.join(", ")),
        };
        writeln!(out, "{text}").map_err(io)?;
    } else if changed.is_empty() {
        writeln!(out, "{}", MigratePhrase::OutNoChange.as_static()).map_err(io)?;
    }
    if matches.get_flag("write") {
        apply(&root, &plan, state)?;
        let text = MigrateText::OutWrote {
            count: plan.changes.len(),
            directory: BACKUP_DIR.to_owned(),
        };
        writeln!(out, "{text}").map_err(io)?;
    } else {
        writeln!(out, "{}", MigratePhrase::OutPreview.as_static()).map_err(io)?;
    }
    Ok(())
}

/// The per-rule counts before and after the plan, for every rule found on either side.
fn compared_rows(
    linter: &dyn Linter,
    root: &Path,
    plan: &Plan,
    renames: &RenameTable,
) -> Result<Vec<RuleDelta>, Error> {
    let before = linter.lint_selected(
        root,
        Phase::Before,
        &plan.before_overlay(root),
        &plan.documents,
    )?;
    let after = linter.lint_selected(root, Phase::After, &plan.overlay(root), &plan.documents)?;
    Ok(compare(&before, &after, renames))
}

/// `--format json`: print the document of the run on `out`, and return the failure of a run
/// that stopped. A blocker or any other failure still prints its document first, so standard
/// output holds the document alone and the caller prints the message on standard error.
fn execute_json(
    matches: &ArgMatches,
    linter: &dyn Linter,
    steering: &str,
    state: &Path,
    out: &mut dyn Write,
    root: &Path,
) -> Result<(), Error> {
    let mode = mode_of(matches);
    let result = json_document(matches, linter, steering, state, root, mode);
    let (doc, outcome) = match result {
        Ok(doc) => (doc, Ok(())),
        Err(e) => {
            let e = e.redacted(root);
            (Output::failed(mode, &e), Err(e))
        }
    };
    let text = serde_json::to_string_pretty(&doc).map_err(|e| Error::Lint(e.to_string()))?;
    writeln!(out, "{text}").map_err(|e| Error::io(root, e))?;
    outcome
}

fn json_document(
    matches: &ArgMatches,
    linter: &dyn Linter,
    steering: &str,
    state: &Path,
    root: &Path,
    mode: Mode,
) -> Result<Output, Error> {
    let mut doc = Output::new(mode);
    if mode == Mode::Restore {
        let done = restore(root, state, matches.get_flag("force"))?;
        doc.restored = done.restored;
        for k in &done.kept {
            representable(k)?;
        }
        doc.kept = done
            .kept
            .iter()
            .map(|k| k.to_string_lossy().into_owned())
            .collect();
        return Ok(doc);
    }
    let options = Options {
        preserve_behavior: matches.get_flag("preserve-behavior"),
    };
    let renames = RenameTable::bundled();
    let plan = plan(root, &renames, options, steering).map_err(|e| {
        let lossy = match &e {
            Error::Dropped(records) => records
                .iter()
                .find(|r| r.file.contains(char::REPLACEMENT_CHARACTER))
                .map(|r| r.file.clone()),
            _ => None,
        };
        lossy.map_or(e, |file| not_utf8(&file))
    })?;
    doc.warnings = plan.warnings.iter().map(|w| sanitize::line(w)).collect();
    if plan.is_empty() {
        return Ok(doc);
    }
    doc.notes = plan.notes.iter().map(|n| sanitize::line(n)).collect();
    for change in &plan.changes {
        representable(&change.path)?;
    }
    doc.set_changes(&plan.changes);
    let rows = compared_rows(linter, root, &plan, &renames)?;
    doc.set_by_rule(&rows.iter().filter(|r| r.changed()).collect::<Vec<_>>());
    doc.incomplete = plan.approximate.iter().map(|a| sanitize::line(a)).collect();
    if mode == Mode::Write {
        apply(root, &plan, state)?;
    }
    Ok(doc)
}

/// The refusal of a path that JSON cannot spell: a consumer resolves the string a report
/// holds, and a lossy `U+FFFD` stands for no single file.
fn not_utf8(shown: &str) -> Error {
    Error::NotUtf8 {
        path: shown.to_owned(),
    }
}

/// Refuse a report path that is not valid UTF-8.
fn representable(path: &Path) -> Result<(), Error> {
    match path.to_str() {
        Some(_) => Ok(()),
        None => Err(not_utf8(&path.to_string_lossy())),
    }
}

fn is_json(matches: &ArgMatches) -> bool {
    matches.get_one::<String>("format").map(String::as_str) == Some("json")
}

fn mode_of(matches: &ArgMatches) -> Mode {
    if matches.get_flag("restore") {
        Mode::Restore
    } else if matches.get_flag("write") {
        Mode::Write
    } else {
        Mode::Preview
    }
}

/// Under `--format json`, print on `out` the document of a run that the caller stopped
/// before [`execute`] could start, such as a per-user cache directory it could not resolve,
/// with the stable `code` and the unescaped `message` of that failure. Standard output then
/// holds that document alone, and the caller prints the message on standard error as for
/// any other failure. Under `--format text` it prints nothing.
///
/// # Errors
/// The failure to write `out`.
pub fn print_refused(
    matches: &ArgMatches,
    code: &str,
    message: &str,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    if !is_json(matches) {
        return Ok(());
    }
    let doc = Output::refused(mode_of(matches), code, message);
    let text = serde_json::to_string_pretty(&doc).map_err(std::io::Error::other)?;
    writeln!(out, "{text}")
}
