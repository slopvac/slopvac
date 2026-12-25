//! `slopvac init`: write a commented `slopvac.toml` and set up agent harnesses
//! (compat rows `cmd:init`, `opt:init:--force`, `--path`, `--skip-agents`, `--harness`,
//! `--no-skills`, `opt:init:--profile` (removed), `behavior:init-flags`,
//! `behavior:init-idempotence`).
//!
//! The template is `templates/slopvac.toml`. A test regenerates it from
//! `schemas/v3/config.schema.json` and fails when the two differ, so it cannot drift.

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::ArgMatches;
use slopvac_agents::{harness, setup};

use crate::cli_messages::IoMessage;
use crate::errors::CliError;
use crate::guarded_write::guard;
use crate::{exit, redact};

mod messages;
#[cfg(test)]
mod template;

use messages::InitText;

/// The entries of the `init` message catalog, for the registry.
#[must_use]
pub fn message_entries() -> &'static [slopvac_messages::Entry] {
    <InitText as slopvac_messages::Catalog>::entries()
}

fn text(message: &InitText) -> String {
    slopvac_messages::render(message)
}

/// The checked-in starter config.
pub const TEMPLATE: &str = include_str!("../../templates/slopvac.toml");

/// The harness used when `--harness` is not given.
pub const DEFAULT_HARNESS: &str = "agents";

/// The `--harness` values.
#[must_use]
pub fn harness_names() -> Vec<&'static str> {
    harness::names()
}

/// How a path appears in a message: as given when relative, redacted when absolute, and
/// escaped for the terminal.
fn shown(path: &Path) -> String {
    slopvac_sanitize::line(&redact::shown_path(
        path,
        &std::env::current_dir().unwrap_or_default(),
    ))
}

/// A temporary sibling that gets the mode a new file gets: `0666` less the umask.
///
/// The mode is applied when the file is created, so no umask is read or changed.
fn temp_sibling(parent: &Path) -> std::io::Result<tempfile::NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    builder.tempfile_in(parent)
}

/// What publishing the config did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Published {
    /// The file was written.
    Wrote,
    /// A file was already there and `--force` was not set.
    Kept,
}

/// Write `text` to `path` through a temporary sibling, so a failed write leaves any
/// existing file as it was.
///
/// With `force` the sibling replaces the file in one step. Without it the sibling is
/// published only if no file exists by then; a file that appeared in between is kept.
///
/// # Errors
/// An I/O error from creating, writing or publishing the file.
pub fn publish(path: &Path, text: &str, force: bool) -> std::io::Result<Published> {
    publish_with(path, text, force, &|| {})
}

/// [`publish`] with a hook that runs after the sibling is written, for tests.
fn publish_with(
    path: &Path,
    text: &str,
    force: bool,
    before_publish: &dyn Fn(),
) -> std::io::Result<Published> {
    if !force && path.exists() {
        return Ok(Published::Kept);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut temp = temp_sibling(parent)?;
    std::io::Write::write_all(&mut temp, text.as_bytes())?;
    if force && let Ok(existing) = std::fs::metadata(path) {
        // Replacing a file keeps its mode, as an in-place edit would.
        temp.as_file().set_permissions(existing.permissions())?;
    }
    temp.as_file().sync_all()?;
    before_publish();
    if force {
        temp.persist(path).map_err(|e| e.error)?;
        return Ok(Published::Wrote);
    }
    match temp.persist_noclobber(path) {
        Ok(_) => Ok(Published::Wrote),
        // A directory that appeared since the check is no config to keep.
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => {
            Err(std::io::ErrorKind::IsADirectory.into())
        }
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(Published::Kept),
        Err(e) => Err(e.error),
    }
}

/// Check every harness of `harnesses` before the config (`config`, spelled `path` by the
/// user) or any steering file is written, and check the config with every file the
/// harnesses write as one set, so a refusal that the tree or the layout of those files
/// predicts
/// leaves nothing behind. A project directory that does not exist yet holds nothing to
/// refuse, and publishing creates it. What another writer changes after these checks can
/// still fail a later write; the config and the files written before that failure stay, and
/// nothing is rolled back.
fn preflight(
    path: &Path,
    config: &Path,
    project: &Path,
    harnesses: &[setup::Options],
) -> Result<(), CliError> {
    let mut planned = Vec::new();
    for opts in harnesses {
        let files = setup::preflight_keeping_unrequested(opts)
            .map_err(|err| crate::owners::agents_error(&err, project))?;
        let name = opts.harness.as_deref().unwrap_or_default();
        planned.extend(files.into_iter().map(|file| (name, file)));
    }
    let config = config.file_name().map_or_else(PathBuf::new, PathBuf::from);
    let error = match layout_conflict(&config, &planned) {
        None => return Ok(()),
        Some(Conflict::Same { harness }) => InitText::ConfigIsHarnessFile {
            path: shown(path),
            harness: harness.to_owned(),
        },
        Some(Conflict::Under {
            file,
            harness,
            inside,
        }) => InitText::LayoutConflict {
            path: if file == config {
                shown(path)
            } else {
                shown(&project.join(file))
            },
            harness: harness.to_owned(),
            target: shown(&project.join(inside)),
        },
    };
    Err(CliError::new("usage", text(&error)))
}

/// Two planned files that cannot both be written.
#[derive(Debug, PartialEq, Eq)]
enum Conflict<'a> {
    /// The config is a file that `harness` writes.
    Same { harness: &'a str },
    /// `inside`, which `harness` writes, lies under `file`, which ends as a regular file.
    Under {
        file: &'a Path,
        harness: &'a str,
        inside: &'a Path,
    },
}

/// The components of `path`, lowercased, so that the comparison holds on a filesystem that
/// folds case too. On one that does not, two names that differ only in case are refused as
/// well, which errs on the side of writing nothing.
fn folded(path: &Path) -> Vec<String> {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

/// The first conflict among the planned files: the config (`config`, relative to the
/// project) and every harness file (`planned`). Every one of them ends as a regular file, so
/// none can be a directory that another one needs, and the config cannot be a harness file.
/// Two harnesses may share a file, such as `AGENTS.md` or a skill.
fn layout_conflict<'a>(
    config: &'a Path,
    planned: &'a [(&'a str, PathBuf)],
) -> Option<Conflict<'a>> {
    let keys: Vec<_> = planned.iter().map(|(_, f)| folded(f)).collect();
    let config_key = folded(config);
    if !config_key.is_empty()
        && let Some(i) = keys.iter().position(|k| *k == config_key)
    {
        return Some(Conflict::Same {
            harness: planned[i].0,
        });
    }
    let files = std::iter::once((config, config_key))
        .chain(
            planned
                .iter()
                .map(|(_, f)| f.as_path())
                .zip(keys.iter().cloned()),
        )
        .filter(|(_, key)| !key.is_empty());
    for (file, key) in files {
        if let Some(i) = keys
            .iter()
            .position(|other| other.len() > key.len() && other.starts_with(&key))
        {
            return Some(Conflict::Under {
                file,
                harness: planned[i].0,
                inside: &planned[i].1,
            });
        }
    }
    None
}

/// Write one output line.
fn say(out: &mut dyn Write, line: &str) -> Result<(), CliError> {
    writeln!(out, "{line}").map_err(|err| {
        CliError::under_code(
            "output-failed",
            &InitText::OutputFailed {
                kind: err.kind().to_string(),
            },
        )
    })
}

/// The requested harnesses without repeats, or the default one when none is named.
fn chosen_harnesses(requested: Vec<String>) -> Vec<String> {
    let mut chosen: Vec<String> = Vec::new();
    for h in requested {
        if !chosen.contains(&h) {
            chosen.push(h);
        }
    }
    if chosen.is_empty() {
        chosen.push(DEFAULT_HARNESS.to_owned());
    }
    chosen
}

fn io_error(path: &Path, err: &std::io::Error) -> CliError {
    CliError::under_code(
        "output-failed",
        &InitText::WriteFailed {
            path: shown(path),
            kind: err.kind().to_string(),
        },
    )
}

/// Run `slopvac init`.
///
/// # Errors
/// A usage error for `--skip-agents` with harness options or for a directory
/// as `--path`; `output-failed` when the file cannot be written; the setup
/// error code when a harness fails.
pub fn run(m: &ArgMatches, out: &mut dyn Write) -> Result<u8, CliError> {
    if m.contains_id("profile")
        && let Some(message) = crate::cli::removed_message("profile")
    {
        return Err(IoMessage::removed_option(message));
    }
    let path = m
        .get_one::<PathBuf>("path")
        .cloned()
        .unwrap_or_else(|| PathBuf::from("slopvac.toml"));
    let harnesses: Vec<String> = m
        .get_many::<String>("harness")
        .map_or_default(|v| v.cloned().collect());
    let no_skills = m.get_flag("no-skills");
    let skip_agents = m.get_flag("skip-agents");
    if skip_agents && (!harnesses.is_empty() || no_skills) {
        return Err(CliError::under_code("usage", &InitText::SkipAgentsConflict));
    }
    let target = guard(&path).map_err(|e| {
        CliError::under_code(
            "output-failed",
            &InitText::WriteFailed {
                path: shown(&path),
                kind: e.reason,
            },
        )
    })?;
    if target.path.is_dir() {
        return Err(CliError::under_code(
            "usage",
            &InitText::DirectoryPath { path: shown(&path) },
        ));
    }
    // The resolved path, not the spelling: `missing/../slopvac.toml` writes to the working
    // directory, but its parent as spelled does not exist.
    let project = target
        .path
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let chosen = chosen_harnesses(harnesses);
    let options = |name: &str| setup::Options {
        harness: Some(name.to_owned()),
        list: false,
        remove: false,
        check: false,
        root: project.clone(),
        block: slopvac_agents::content::BlockKind::Standard,
        no_skill: no_skills,
        agent: false,
        reviewer_model: None,
    };
    if !skip_agents {
        let planned: Vec<_> = chosen.iter().map(|name| options(name)).collect();
        preflight(&path, &target.path, &project, &planned)?;
    }
    match publish(&target.path, TEMPLATE, m.get_flag("force")).map_err(|e| io_error(&path, &e))? {
        Published::Wrote => say(out, &text(&InitText::Wrote { path: shown(&path) }))?,
        Published::Kept => say(out, &text(&InitText::Kept { path: shown(&path) }))?,
    }
    let detection = slopvac_styles::detect_house_styles(&project);
    for found in &detection.suggestions {
        say(
            out,
            &text(&InitText::HouseStyle {
                description: found.describe(),
            }),
        )?;
    }
    // Info notice, in the report text form `notice[<code>]: <message>`. Detection
    // never fails, so init still succeeds.
    for skipped in &detection.skipped {
        let label = slopvac_fs::display_under_root(&project.join(&skipped.file), &project);
        let notice = slopvac_report::render_notice(&skipped.notice(&label));
        say(out, &notice)?;
    }
    if !skip_agents {
        say(
            out,
            &text(&InitText::Harnesses {
                names: chosen.join(", "),
            }),
        )?;
        let root = project.clone();
        for name in &chosen {
            let outcome = setup::install_keeping_unrequested(&options(name))
                .map_err(|err| crate::owners::agents_error(&err, &root))?;
            for line in outcome.lines {
                say(
                    out,
                    &slopvac_sanitize::line(&redact::redact_root(&line, &root)),
                )?;
            }
        }
    }
    say(out, &text(&InitText::Next))?;
    Ok(exit::PASS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream that fails every write, as a closed pipe does.
    struct ClosedPipe;

    impl Write for ClosedPipe {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_write_to_the_output_stream_is_output_failed() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("slopvac.toml");
        let matches = crate::cli::command()
            .try_get_matches_from(vec![
                std::ffi::OsString::from("slopvac"),
                "init".into(),
                "--skip-agents".into(),
                "--path".into(),
                config.into_os_string(),
            ])
            .unwrap();
        let (_, init) = matches.subcommand().unwrap();
        let err = run(init, &mut ClosedPipe).unwrap_err();
        assert_eq!(err.code, "output-failed");
        assert_eq!(err.message, "cannot write output: broken pipe");
    }

    #[test]
    fn a_file_that_appears_before_publishing_is_kept_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("slopvac.toml");
        let racer = file.clone();
        let result = publish_with(&file, "ours\n", false, &|| {
            std::fs::write(&racer, "theirs\n").unwrap();
        })
        .unwrap();
        assert_eq!(result, Published::Kept);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs\n");
    }

    #[test]
    fn force_replaces_a_file_that_appeared_before_publishing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("slopvac.toml");
        let racer = file.clone();
        let result = publish_with(&file, "ours\n", true, &|| {
            std::fs::write(&racer, "theirs\n").unwrap();
        })
        .unwrap();
        assert_eq!(result, Published::Wrote);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "ours\n");
    }

    #[test]
    fn no_temporary_file_is_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("slopvac.toml");
        publish(&file, "x\n", false).unwrap();
        publish(&file, "y\n", false).unwrap();
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["slopvac.toml"]);
    }

    fn planned(files: &[(&'static str, &str)]) -> Vec<(&'static str, PathBuf)> {
        files.iter().map(|(h, f)| (*h, PathBuf::from(f))).collect()
    }

    #[test]
    fn two_harnesses_may_share_a_file() {
        let files = planned(&[
            ("agents", "AGENTS.md"),
            ("codex", "AGENTS.md"),
            ("agents", ".agents/skills/slopvac-prose/SKILL.md"),
            ("codex", ".agents/skills/slopvac-prose/SKILL.md"),
        ]);
        assert_eq!(layout_conflict(Path::new("slopvac.toml"), &files), None);
    }

    #[test]
    fn a_config_that_a_harness_needs_as_a_directory_conflicts_in_any_case() {
        let files = planned(&[("agents", "AGENTS.md"), ("omp", ".omp/AGENTS.md")]);
        for config in [".omp", ".OMP"] {
            assert_eq!(
                layout_conflict(Path::new(config), &files),
                Some(Conflict::Under {
                    file: Path::new(config),
                    harness: "omp",
                    inside: Path::new(".omp/AGENTS.md"),
                }),
                "{config}"
            );
        }
    }

    #[test]
    fn a_config_that_is_a_harness_file_conflicts_in_any_case() {
        let files = planned(&[("claude", "CLAUDE.md"), ("agents", "AGENTS.md")]);
        for config in ["AGENTS.md", "agents.md"] {
            assert_eq!(
                layout_conflict(Path::new(config), &files),
                Some(Conflict::Same { harness: "agents" }),
                "{config}"
            );
        }
    }

    /// Every entry under `dir`, with `/` after a directory, so an empty directory or a
    /// leftover temporary file shows.
    fn entries(dir: &Path) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                let name = e.file_name().to_string_lossy().into_owned();
                if e.file_type().unwrap().is_dir() {
                    format!("{name}/")
                } else {
                    name
                }
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn a_directory_that_appears_before_publishing_fails_and_leaves_no_temporary_file() {
        for force in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join(".omp");
            let racer = file.clone();
            let err = publish_with(&file, "ours\n", force, &|| {
                std::fs::create_dir(&racer).unwrap();
            })
            .unwrap_err();
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::IsADirectory,
                "force={force}"
            );
            assert_eq!(entries(dir.path()), [".omp/"], "force={force}");
            assert!(entries(&file).is_empty(), "force={force}");
        }
    }
}
