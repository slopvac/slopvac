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
use slopvac_agents::{harness, init_plan, setup};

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

/// Plan every harness of `harnesses` next to the config (`config`, spelled `path` by the
/// user) and check the config with every file the harnesses write as one set, resolved
/// through links, before the config or any steering file is written. A refusal that the tree
/// or the layout of those files predicts leaves nothing behind and is a usage error when the
/// layout is at fault. A project directory that does not exist yet holds nothing to refuse,
/// and publishing creates it. What another writer changes after these checks can still fail
/// a later write; the config and the files written before that failure stay, and nothing is
/// rolled back.
fn planned(
    path: &Path,
    config: &Path,
    force: bool,
    harnesses: &[setup::Options],
) -> Result<init_plan::InitPlan, CliError> {
    let project = config.parent().unwrap_or_else(|| Path::new("."));
    let name = config.file_name().map_or_else(PathBuf::new, PathBuf::from);
    let config = init_plan::Config {
        name: &name,
        written: force || !config.exists(),
    };
    // Spelled next to the config as the user named it, without resolving a link on the way:
    // the plan already did, and a dangling link has no physical path to show.
    let beside = |rel: &Path| {
        let rel = slopvac_sanitize::line(&rel.display().to_string());
        match path.parent().filter(|p| !p.as_os_str().is_empty()) {
            Some(parent) => format!("{}/{rel}", shown(parent)),
            None => rel,
        }
    };
    let shown_rel = |d: &init_plan::Destination| {
        if d.role == init_plan::Role::Config {
            return shown(path);
        }
        beside(&d.path)
    };
    let error = match init_plan::plan(project, config, harnesses) {
        Ok(plan) => return Ok(plan),
        Err(init_plan::PlanError::Setup(err)) => {
            return Err(crate::owners::agents_error(&err, project));
        }
        Err(init_plan::PlanError::Same { first, second }) => {
            match (first.harness, second.harness) {
                (None, Some(harness)) | (Some(harness), None) => InitText::ConfigIsHarnessFile {
                    path: shown(path),
                    harness: harness.to_owned(),
                },
                (first_harness, second_harness) => InitText::RoleConflict {
                    path: shown_rel(&first),
                    harness: first_harness.unwrap_or_default().to_owned(),
                    role: role_word(first.role),
                    other: shown_rel(&second),
                    other_harness: second_harness.unwrap_or_default().to_owned(),
                    other_role: role_word(second.role),
                },
            }
        }
        Err(init_plan::PlanError::Dangling { link, path }) => InitText::DanglingLink {
            link: beside(&link),
            path: beside(&path),
        },
        Err(init_plan::PlanError::Under { file, inside }) => InitText::LayoutConflict {
            path: shown_rel(&file),
            harness: inside.harness.unwrap_or_default().to_owned(),
            target: shown_rel(&inside),
        },
    };
    Err(CliError::new("usage", text(&error)))
}

/// How a refusal names what a harness file is for.
fn role_word(role: init_plan::Role) -> String {
    text(&match role {
        init_plan::Role::Config => InitText::RoleConfig,
        init_plan::Role::Steering => InitText::RoleSteering,
        init_plan::Role::Skill => InitText::RoleSkill,
        init_plan::Role::Agent => InitText::RoleAgent,
    })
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
    let force = m.get_flag("force");
    let plan = if skip_agents {
        None
    } else {
        let requested: Vec<_> = chosen.iter().map(|name| options(name)).collect();
        Some(planned(&path, &target.path, force, &requested)?)
    };
    match publish(&target.path, TEMPLATE, force).map_err(|e| io_error(&path, &e))? {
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
    if let Some(plan) = &plan {
        say(
            out,
            &text(&InitText::Harnesses {
                names: chosen.join(", "),
            }),
        )?;
        let root = project.clone();
        // The checked plan, not a new lookup: publishing the config must not change a target.
        for harness in &plan.harnesses {
            let outcome = init_plan::install(harness)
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
