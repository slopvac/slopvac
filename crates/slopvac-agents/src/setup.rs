//! `slopvac setup`: install, check, list or remove harness steering.

use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command, builder::PossibleValuesParser};
use slopvac_model::{Notice, NoticeLevel};

use crate::block::{self, State};
use crate::content::{self, BlockKind};
use crate::error::{AgentsError, notice};
use crate::fsx::Project;
use crate::guidance::Guidance;
use crate::harness::{self, AgentFormat, Harness};
use crate::managed;
use crate::messages::{AgentsMessage, AgentsPhrase, AgentsText, quoted};
use crate::setup_output::{BuiltinFile, FileAction, FileState};

mod landing;

/// Exit code: pass.
pub const EXIT_OK: u8 = 0;
/// Exit code: a check found missing or stale files.
pub const EXIT_FINDINGS: u8 = 1;
/// Exit code: a file is malformed, so the check is incomplete.
pub const EXIT_INCOMPLETE: u8 = 2;

/// What one setup invocation asks for.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools, reason = "one bool per CLI flag")]
pub struct Options {
    /// The harness, required unless `list`.
    pub harness: Option<String>,
    /// Print the files of each harness.
    pub list: bool,
    /// Remove what setup wrote.
    pub remove: bool,
    /// Report state without writing.
    pub check: bool,
    /// Project directory.
    pub root: PathBuf,
    /// Steering block size.
    pub block: BlockKind,
    /// Skip the skill.
    pub no_skill: bool,
    /// Install the reviewer agent file.
    pub agent: bool,
    /// Model written into the reviewer agent file.
    pub reviewer_model: Option<String>,
}

/// Printed lines and the exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// One line per file.
    pub lines: Vec<String>,
    /// Exit code.
    pub exit: u8,
    /// Warnings that leave the exit code alone.
    pub notices: Vec<Notice>,
    /// One entry per line of a built-in install, check or removal, for `--format json`. Empty
    /// for `--list`.
    pub files: Vec<BuiltinFile>,
}

/// The `setup` subcommand, for the CLI epic to mount.
#[must_use]
pub fn command() -> Command {
    Command::new("setup")
        .about(AgentsPhrase::SetupAbout.as_static())
        .arg(
            Arg::new("harness")
                .value_name("HARNESS")
                .help(AgentsPhrase::SetupHarness.as_static())
                .value_parser(HarnessParser(PossibleValuesParser::new(harness::names()))),
        )
        .arg(
            Arg::new("apply")
                .long("apply")
                .action(ArgAction::SetTrue)
                .conflicts_with_all(["check", "remove"])
                .help(AgentsPhrase::SetupApply.as_static()),
        )
        .arg(
            Arg::new("allow-path")
                .long("allow-path")
                .value_name("PATH")
                .action(ArgAction::Append)
                .help(AgentsPhrase::SetupAllowPath.as_static()),
        )
        .arg(
            Arg::new("list")
                .long("list")
                .action(ArgAction::SetTrue)
                // `--list` reads and prints. Next to a harness or a write flag it would be a
                // second command, so clap refuses the pair before anything is dispatched.
                .conflicts_with_all(["harness", "apply", "check", "remove", "diff"])
                .help(AgentsPhrase::SetupList.as_static()),
        )
        .arg(
            Arg::new("remove")
                .long("remove")
                .action(ArgAction::SetTrue)
                .conflicts_with("check")
                .help(AgentsPhrase::SetupRemove.as_static()),
        )
        .arg(
            Arg::new("check")
                .long("check")
                .action(ArgAction::SetTrue)
                .help(AgentsPhrase::SetupCheck.as_static()),
        )
        .arg(
            Arg::new("diff")
                .long("diff")
                .action(ArgAction::SetTrue)
                .help(AgentsPhrase::SetupDiff.as_static()),
        )
        .arg(
            Arg::new("format")
                .long("format")
                .value_name("FORMAT")
                .value_parser(["text", "json"])
                .default_value("text")
                .help(AgentsPhrase::SetupFormat.as_static()),
        )
        .arg(
            Arg::new("root")
                .long("root")
                .value_name("DIR")
                .default_value(".")
                .value_parser(clap::value_parser!(PathBuf))
                .help(AgentsPhrase::SetupRoot.as_static()),
        )
        .arg(
            Arg::new("block")
                .long("block")
                .value_parser(["minimal", "standard"])
                .default_value("standard")
                .help(AgentsPhrase::SetupBlock.as_static()),
        )
        .arg(
            Arg::new("no-skill")
                .long("no-skill")
                .action(ArgAction::SetTrue)
                .help(AgentsPhrase::SetupNoSkill.as_static()),
        )
        .arg(
            Arg::new("agent")
                .long("agent")
                .action(ArgAction::SetTrue)
                .help(AgentsPhrase::SetupAgent.as_static()),
        )
        .arg(
            Arg::new("reviewer-model")
                .long("reviewer-model")
                .value_name("MODEL")
                .requires("agent")
                .help(AgentsPhrase::SetupReviewerModel.as_static()),
        )
}

/// The harness argument: a built-in harness name, or `<plugin>:<harness>` for a plugin recipe.
#[derive(Clone)]
struct HarnessParser(PossibleValuesParser);

impl clap::builder::TypedValueParser for HarnessParser {
    type Value = String;

    fn parse_ref(
        &self,
        cmd: &Command,
        arg: Option<&Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<String, clap::Error> {
        match value.to_str() {
            // A name that is no built-in harness is a plugin recipe: `<plugin>:<harness>`, or a
            // bare name that one listed recipe claims. The run resolves it against the config.
            Some(text) if !text.is_empty() => Ok(text.to_owned()),
            _ => self.0.parse_ref(cmd, arg, value),
        }
    }

    fn possible_values(
        &self,
    ) -> Option<Box<dyn Iterator<Item = clap::builder::PossibleValue> + '_>> {
        self.0.possible_values()
    }
}

/// Whether the harness argument names a plugin recipe, `<plugin>:<harness>`.
#[must_use]
pub fn plugin_recipe(matches: &ArgMatches) -> Option<&str> {
    matches
        .get_one::<String>("harness")
        .map(String::as_str)
        .filter(|h| h.contains(':'))
}

/// The harness argument when it is a bare name that no built-in harness uses, or a built-in alias
/// (`pi`) that a listed recipe may claim before the alias applies (design, section 6.1).
#[must_use]
pub fn bare_name(matches: &ArgMatches) -> Option<&str> {
    matches
        .get_one::<String>("harness")
        .map(String::as_str)
        .filter(|h| !h.contains(':') && (harness::find(h).is_none() || harness::is_alias(h)))
}

/// Whether `--format json` was given.
#[must_use]
pub fn json(matches: &ArgMatches) -> bool {
    matches.get_one::<String>("format").map(String::as_str) == Some("json")
}

/// Read [`Options`] from parsed arguments.
#[must_use]
pub fn options(matches: &ArgMatches) -> Options {
    Options {
        harness: matches.get_one::<String>("harness").cloned(),
        list: matches.get_flag("list"),
        remove: matches.get_flag("remove"),
        check: matches.get_flag("check"),
        root: matches
            .get_one::<PathBuf>("root")
            .cloned()
            .unwrap_or_else(|| ".".into()),
        block: match matches.get_one::<String>("block").map(String::as_str) {
            Some("minimal") => BlockKind::Minimal,
            _ => BlockKind::Standard,
        },
        no_skill: matches.get_flag("no-skill"),
        agent: matches.get_flag("agent"),
        reviewer_model: matches.get_one::<String>("reviewer-model").cloned(),
    }
}

/// Run the parsed `setup` command.
pub fn run(matches: &ArgMatches) -> Result<Outcome, AgentsError> {
    let mut opts = options(matches);
    // `--list` and `--remove` need no config, so a broken one must not stop them.
    // `--no-skill` wins; otherwise the skill goes when write and review are both off.
    let needs_config = !opts.list && !opts.remove && !opts.no_skill;
    if needs_config && !Guidance::load(&opts.root, None)?.skill_wanted() {
        opts.no_skill = true;
    }
    execute(&opts)
}

fn usage(message: impl Into<String>) -> AgentsError {
    AgentsError::usage(message)
}

struct Plan {
    project: Project,
    harness: Harness,
    steering: PathBuf,
    skill: Option<PathBuf>,
    agent: Option<PathBuf>,
    block_text: String,
    skill_text: Option<String>,
    agent_text: Option<String>,
    /// The reviewer agent is wanted but its model is unset.
    reviewer_model_unset: bool,
}

type Paths = (PathBuf, Option<PathBuf>, Option<PathBuf>);

fn paths(h: &Harness, project: &Project) -> Result<Paths, AgentsError> {
    Ok((h.steering_path(project)?, h.skill_path()?, h.agent_path()?))
}

/// Each built-in harness with the files setup writes for it, as the root displays them.
///
/// # Errors
/// A harness path leaves the root.
pub fn builtin_files(root: &Path) -> Result<Vec<(String, Vec<String>)>, AgentsError> {
    let project = Project::open(root)?;
    let mut out = Vec::new();
    for h in &harness::HARNESSES {
        let (steering, skill, agent) = paths(h, &project)?;
        let files = [Some(steering), skill, agent]
            .into_iter()
            .flatten()
            .map(|f| project.display(&f))
            .collect();
        out.push((h.name.to_owned(), files));
    }
    Ok(out)
}

/// The line of `--list` for a harness that a listed plugin's recipe claims.
#[must_use]
pub fn recipe_list_line(harness: &str, plugin: &str, hook: &str, status: &str) -> String {
    AgentsText::RecipeListLine {
        harness: harness.to_owned(),
        hook: format!("{plugin}:{hook}"),
        status: status.to_owned(),
    }
    .to_string()
}

fn list(project: &Project) -> Result<Outcome, AgentsError> {
    let mut lines = Vec::new();
    for h in &harness::HARNESSES {
        let (steering, skill, agent) = paths(h, project)?;
        let mut line = format!("{:8} {}", h.name, project.display(&steering));
        for extra in [skill, agent].into_iter().flatten() {
            line.push_str("  ");
            line.push_str(&project.display(&extra));
        }
        lines.push(line);
    }
    Ok(Outcome {
        lines,
        exit: EXIT_OK,
        notices: Vec::new(),
        files: Vec::new(),
    })
}

/// The harness `opts` names, once its options pass the checks that every run makes.
fn checked(opts: &Options) -> Result<Harness, AgentsError> {
    let name = opts
        .harness
        .as_deref()
        .ok_or_else(|| usage(AgentsPhrase::HarnessRequired.as_static()))?;
    let harness = harness::find(name).ok_or_else(|| {
        usage(
            AgentsText::HarnessUnknown {
                name: quoted(name),
                choices: harness::names().join(", "),
            }
            .to_string(),
        )
    })?;
    if opts.check && opts.remove {
        return Err(usage(AgentsPhrase::CheckRemove.as_static()));
    }
    if opts.agent && harness.agent_format().is_none() {
        return Err(usage(
            AgentsText::NoAgentFile {
                harness: name.to_owned(),
            }
            .to_string(),
        ));
    }
    if let Some(m) = &opts.reviewer_model {
        if !opts.agent {
            return Err(usage(AgentsPhrase::ModelNeedsAgent.as_static()));
        }
        if !content::valid_model(m) {
            return Err(usage(
                AgentsText::ModelInvalid { model: quoted(m) }.to_string(),
            ));
        }
        if let Some(format) = harness.agent_format() {
            content::check_model_format(format, m).map_err(|message| {
                AgentsError::coded(&AgentsMessage::ReviewerModelFormat { message })
            })?;
        }
    }
    Ok(harness)
}

fn plan(opts: &Options) -> Result<Plan, AgentsError> {
    let harness = checked(opts)?;
    // `inherit` leaves the choice to the harness, which is the same as no model.
    let model = opts
        .reviewer_model
        .as_deref()
        .filter(|m| *m != content::INHERIT);
    let project = Project::open(&opts.root)?;
    let (steering, skill, agent) = paths(&harness, &project)?;
    Ok(Plan {
        project,
        steering,
        skill,
        agent,
        block_text: content::steering_block(opts.block),
        skill_text: (!opts.no_skill).then(content::skill_stub),
        agent_text: harness
            .agent_format()
            .filter(|_| opts.agent)
            .map(|fmt| content::reviewer_agent(fmt, model)),
        reviewer_model_unset: opts.agent && model.is_none(),
        harness,
    })
}

fn notices(p: &Plan) -> Result<Vec<Notice>, AgentsError> {
    if !p.reviewer_model_unset {
        return Ok(Vec::new());
    }
    let picks = match p.harness.agent_format() {
        Some(AgentFormat::Claude) => AgentsPhrase::PicksClaude,
        _ => AgentsPhrase::PicksOpencode,
    };
    Ok(vec![notice(
        NoticeLevel::Warning,
        &AgentsMessage::ReviewerModelUnset {
            picks: picks.as_static().to_owned(),
        },
    )?])
}

/// The skill path setup writes (or deletes) under `unrequested`, and the skill it leaves
/// in place because another harness that shares it still uses it.
fn skill_split(
    p: &Plan,
    unrequested: Unrequested,
) -> Result<(Option<&PathBuf>, Option<&PathBuf>), AgentsError> {
    let Some(skill) = p.skill.as_ref() else {
        return Ok((None, None));
    };
    if p.skill_text.is_some() {
        return Ok((Some(skill), None));
    }
    if unrequested == Unrequested::Keep || skill_in_use_elsewhere(p)? {
        return Ok((None, Some(skill)));
    }
    Ok((Some(skill), None))
}

fn check(p: &Plan) -> Result<Outcome, AgentsError> {
    let mut states = vec![(
        block::block_state(&p.project, &p.steering, &p.block_text),
        &p.steering,
    )];
    let (skill, retained) = skill_split(p, Unrequested::Remove)?;
    if let Some(s) = skill {
        states.push((managed::state(&p.project, s, p.skill_text.as_deref()), s));
    }
    if let Some(a) = &p.agent {
        states.push((managed::state(&p.project, a, p.agent_text.as_deref()), a));
    }
    if let Some(kept) = retained {
        let targets: Vec<&Path> = states.iter().map(|(_, path)| path.as_path()).collect();
        retained_is_distinct(&p.project, kept, &targets)?;
    }
    let exit = if states.iter().any(|(s, _)| *s == State::Malformed) {
        EXIT_INCOMPLETE
    } else if states
        .iter()
        .all(|(s, _)| matches!(s, State::Current | State::Disabled))
    {
        EXIT_OK
    } else {
        EXIT_FINDINGS
    };
    let lines = states
        .iter()
        .map(|(s, path)| format!("{} {}", s.word(), p.project.display(path)))
        .collect();
    let files = states
        .iter()
        .map(|(s, path)| BuiltinFile {
            action: file_action(p, path),
            path: p.project.display(path),
            state: match s {
                State::Missing => FileState::Missing,
                State::Current => FileState::Current,
                State::Stale => FileState::Stale,
                State::Malformed => FileState::Malformed,
                State::Disabled => FileState::Disabled,
            },
        })
        .collect();
    Ok(Outcome {
        lines,
        exit,
        notices: notices(p)?,
        files,
    })
}

/// Refuse a layout where two targets are one file, so a write to one cannot change the
/// other. Compares file identities (see `Project::identity`) of every target before any
/// write. The steering file comes first; a managed file that shares its identity, or
/// another managed file's, is an unsafe target.
fn distinct_destinations(project: &Project, targets: &[&Path]) -> Result<(), AgentsError> {
    let mut seen = Vec::new();
    for rel in targets {
        let id = project.identity(rel)?;
        if seen.contains(&id) {
            return Err(AgentsError::UnsafeTarget(rel.display().to_string()));
        }
        seen.push(id);
    }
    Ok(())
}

/// Refuse a retained destination that is the same file as a target the command writes.
/// Setup does not touch the retained file, so it is identified read-only, following every
/// link. Only a destination that names no file, or a different one, is skipped. A link
/// that loops (`ELOOP`) names no file, so it is no alias; every other error refuses. A
/// looping write target still refuses, in `distinct_destinations`.
fn retained_is_distinct(
    project: &Project,
    retained: &Path,
    targets: &[&Path],
) -> Result<(), AgentsError> {
    let id = match project.retained_identity(retained) {
        Ok(Some(id)) => id,
        Ok(None) => return Ok(()),
        Err(AgentsError::Io { source, .. }) if slopvac_fs::is_symlink_loop(&source) => {
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    for rel in targets {
        if project.identity(rel)? == id {
            return Err(AgentsError::UnsafeTarget(retained.display().to_string()));
        }
    }
    Ok(())
}

/// Whether another harness that shares the skill keeps a steering block after this
/// removal. A steering file that is the same file as the removed one does not count. The
/// removed file and each other file are compared with the confined resolver, which the
/// steering reads use too; only when it refuses an untouched file under the write policy
/// (`UnsafeTarget`) is that file compared by its ambient metadata (`retained_identity`),
/// looked up relative to the open project directory, where no file, and an `ELOOP` (a
/// cycle, or a chain past the OS link limit), mean a different one.
/// Every other error, and a failed `steering_path` lookup, refuses the removal.
fn skill_in_use_elsewhere(p: &Plan) -> Result<bool, AgentsError> {
    let removed = p.project.identity(&p.steering)?;
    for other in harness::HARNESSES
        .iter()
        .filter(|o| p.harness.shares_skills_with(o))
    {
        let steering = other.steering_path(&p.project)?;
        let same = match p.project.identity(&steering) {
            Ok(id) => id == removed,
            Err(AgentsError::UnsafeTarget(_)) => {
                match p.project.retained_identity(&steering) {
                    Ok(id) => id.as_ref() == Some(&removed),
                    // An ELOOP (a cycle, or a chain past the OS link limit) names no file:
                    // the OS cannot open that path from the project directory either, so no
                    // harness reads it.
                    Err(AgentsError::Io { source, .. }) if slopvac_fs::is_symlink_loop(&source) => {
                        false
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        };
        if !same && block::may_hold_block(&p.project, &steering) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Remove what setup wrote. Every target is checked before any write, so a refusal leaves
/// every file unchanged. A write that fails after an earlier one succeeded, and a change by
/// another writer, are not rolled back.
fn remove(p: &Plan) -> Result<Outcome, AgentsError> {
    let project = &p.project;
    let keep_skill = p.skill.is_some() && skill_in_use_elsewhere(p)?;
    // Check every target before writing any, so a refusal leaves every file unchanged. A write that
    // fails after an earlier one succeeded, and a change by another writer, are not rolled back.
    let managed_targets: Vec<&Path> = p
        .skill
        .iter()
        .filter(|_| !keep_skill)
        .chain(&p.agent)
        .map(PathBuf::as_path)
        .collect();
    // A skill that stays is still a destination: removing the steering block must not
    // rewrite it. Only the targets that go get the ownership check below.
    let mut all = vec![p.steering.as_path()];
    all.extend(managed_targets.iter().copied());
    distinct_destinations(project, &all)?;
    if let Some(kept) = p.skill.as_deref().filter(|_| keep_skill) {
        retained_is_distinct(project, kept, &all)?;
    }
    block::preflight_removal(project, &p.steering)?;
    for path in managed_targets {
        managed::preflight(project, path)?;
    }
    let mut rows = vec![removal_row(
        project,
        &p.steering,
        block::remove_block(project, &p.steering)?,
    )];
    if let Some(s) = &p.skill {
        if keep_skill {
            let path = project.display(s);
            rows.push((
                AgentsText::StatusKept { path: path.clone() }.to_string(),
                BuiltinFile {
                    action: FileAction::Remove,
                    path,
                    state: FileState::Kept,
                },
            ));
        } else {
            rows.push(removal_row(project, s, managed::sync(project, s, None)?));
        }
    }
    if let Some(a) = &p.agent {
        rows.push(removal_row(project, a, managed::sync(project, a, None)?));
    }
    let (lines, files) = rows.into_iter().unzip();
    Ok(Outcome {
        lines,
        exit: EXIT_OK,
        notices: Vec::new(),
        files,
    })
}

/// The line and the file entry of a removal that `changed` the file or left it as it was.
fn removal_row(project: &Project, path: &Path, changed: bool) -> (String, BuiltinFile) {
    (
        status(project, Verb::Removed, changed, path),
        BuiltinFile {
            action: FileAction::Remove,
            path: project.display(path),
            state: if changed {
                FileState::Removed
            } else {
                FileState::Unchanged
            },
        },
    )
}

/// Whether `install` removes managed files that this run did not ask for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unrequested {
    /// `setup` semantics: no skill or reviewer text means delete the managed file.
    Remove,
    /// `init` semantics: leave such files alone.
    Keep,
}

/// The targets `install` writes under `unrequested`, and the skill it keeps in place.
struct Targets<'p> {
    skill: Option<&'p PathBuf>,
    agent: Option<&'p PathBuf>,
    retained: Option<&'p PathBuf>,
}

/// Check every target of `p` before writing any, so a refusal leaves every file unchanged.
fn preflight(p: &Plan, unrequested: Unrequested) -> Result<Targets<'_>, AgentsError> {
    let project = &p.project;
    // An unrequested skill goes only when no other harness that shares it still uses it.
    let (skill, retained) = skill_split(p, unrequested)?;
    let agent = p
        .agent
        .as_ref()
        .filter(|_| p.agent_text.is_some() || unrequested == Unrequested::Remove);
    let mut all = vec![p.steering.as_path()];
    all.extend(skill.into_iter().chain(agent).map(PathBuf::as_path));
    distinct_destinations(project, &all)?;
    if let Some(kept) = retained {
        retained_is_distinct(project, kept, &all)?;
    }
    block::preflight(project, &p.steering, &p.block_text)?;
    for path in skill.into_iter().chain(agent) {
        managed::preflight(project, path)?;
    }
    Ok(Targets {
        skill,
        agent,
        retained,
    })
}

fn install(p: &Plan, unrequested: Unrequested) -> Result<Outcome, AgentsError> {
    let project = &p.project;
    // A write that fails after an earlier one succeeded, and a change by another writer, are
    // not rolled back.
    let Targets { skill, agent, .. } = preflight(p, unrequested)?;
    let preamble = if p.harness.name == "kiro" && !project.exists(&p.steering)? {
        "---\ninclusion: always\n---"
    } else {
        ""
    };
    let mut lines = Vec::new();
    let mut files = Vec::new();
    let mut changed_files = Vec::new();
    let mut step = |path: &Path,
                    expected: Option<&str>,
                    run: &dyn Fn() -> Result<bool, AgentsError>| match run() {
        Ok(changed) => {
            if changed {
                changed_files.push(path.display().to_string());
            }
            // A managed file with no expected text is deleted, not written.
            let deleting = path != p.steering && expected.is_none();
            let verb = if deleting {
                Verb::Removed
            } else {
                Verb::Updated
            };
            lines.push(status(project, verb, changed, path));
            files.push(BuiltinFile {
                action: if deleting {
                    FileAction::Remove
                } else {
                    file_action(p, path)
                },
                path: project.display(path),
                state: match (changed, deleting) {
                    (false, _) => FileState::Unchanged,
                    (true, true) => FileState::Removed,
                    (true, false) => FileState::Committed,
                },
            });
            Ok(())
        }
        Err(source) if changed_files.is_empty() => Err(source),
        Err(source) => Err(AgentsError::Partial {
            changed: changed_files.clone(),
            source: Box::new(source),
        }),
    };
    step(&p.steering, Some(&p.block_text), &|| {
        block::update_block(project, &p.steering, &p.block_text, preamble)
    })?;
    if let Some(s) = skill {
        step(s, p.skill_text.as_deref(), &|| {
            managed::sync(project, s, p.skill_text.as_deref())
        })?;
    }
    if let Some(a) = agent {
        step(a, p.agent_text.as_deref(), &|| {
            managed::sync(project, a, p.agent_text.as_deref())
        })?;
    }
    Ok(Outcome {
        lines,
        exit: EXIT_OK,
        notices: notices(p)?,
        files,
    })
}

/// What setup does with `path` of `p`: the steering file takes a marked block, every other file
/// is written whole.
fn file_action(p: &Plan, path: &Path) -> FileAction {
    if path == p.steering {
        FileAction::Merge
    } else {
        FileAction::Write
    }
}

/// What a changed file reports: the managed text was taken out or put in.
#[derive(Clone, Copy)]
enum Verb {
    Removed,
    Updated,
}

fn status(project: &Project, verb: Verb, changed: bool, path: &Path) -> String {
    let path = project.display(path);
    match (changed, verb) {
        (false, _) => AgentsText::StatusUnchanged { path },
        (true, Verb::Removed) => AgentsText::StatusRemoved { path },
        (true, Verb::Updated) => AgentsText::StatusUpdated { path },
    }
    .to_string()
}

/// Run setup with explicit options.
pub fn execute(opts: &Options) -> Result<Outcome, AgentsError> {
    if opts.list {
        return list(&Project::open(&opts.root)?);
    }
    let p = plan(opts)?;
    if opts.check {
        check(&p)
    } else if opts.remove {
        remove(&p)
    } else {
        install(&p, Unrequested::Remove)
    }
}

/// Install steering without touching what the options do not ask for.
///
/// `--no-skill` leaves an existing managed skill in place, and an options set
/// without `agent` leaves an existing managed reviewer file in place. `execute`
/// deletes an unrequested reviewer file, and an unrequested skill unless another harness
/// that shares it still keeps a steering block (the skill then stays, and a layout where
/// that skill is the steering file or another target is refused before any write).
/// `slopvac init` uses this form so a re-run never removes files.
///
/// # Errors
/// As [`execute`]; also a usage error when `list`, `remove` or `check` is set.
pub fn install_keeping_unrequested(opts: &Options) -> Result<Outcome, AgentsError> {
    if opts.list || opts.remove || opts.check {
        return Err(usage(AgentsPhrase::InstallFlags.as_static()));
    }
    install(&plan(opts)?, Unrequested::Keep)
}

/// What a target is to the run that touches it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// A steering file, which takes the shared block.
    Steering,
    /// A managed file, written whole.
    Managed,
}

/// The targets of several installs, each as the key of where a write to it lands (see
/// [`landing::key`]) and as spelled.
#[derive(Default)]
struct Landings {
    /// Every target a run writes, with every steering file its harness could pick.
    written: Vec<(PathBuf, Role, PathBuf)>,
    kept: Vec<(PathBuf, PathBuf)>,
}

impl Landings {
    fn add(&mut self, opts: &Options) -> Result<(), AgentsError> {
        if opts.list || opts.remove || opts.check {
            return Err(usage(AgentsPhrase::InstallFlags.as_static()));
        }
        // Only a root that does not exist takes the `else` branch; any other root, also a
        // file, gets the checks of install, which refuse it as install does.
        let exists = opts
            .root
            .try_exists()
            .map_err(|e| AgentsError::io(".", e))?;
        let (harness, managed, kept) = if exists {
            let p = plan(opts)?;
            let t = preflight(&p, Unrequested::Keep)?;
            let managed: Vec<PathBuf> = t.skill.into_iter().chain(t.agent).cloned().collect();
            (p.harness, managed, t.retained.cloned())
        } else {
            // A project directory that does not exist yet holds no file to check or keep.
            let harness = checked(opts)?;
            let skill = harness.skill_path()?.filter(|_| !opts.no_skill);
            let agent = harness.agent_path()?.filter(|_| opts.agent);
            (harness, skill.into_iter().chain(agent).collect(), None)
        };
        let land = |rel: &Path| match landing::key(&opts.root.join(rel)) {
            Ok(at) => Ok(at.map(|at| (at, rel.to_owned()))),
            Err(e) => Err(AgentsError::io(rel, e)),
        };
        // Codex picks the override once an earlier run gives it text, so every steering file
        // the harness could pick counts as written.
        let steering = harness.steering_candidates()?;
        let roles = steering
            .iter()
            .map(|rel| (rel, Role::Steering))
            .chain(managed.iter().map(|rel| (rel, Role::Managed)));
        for (rel, role) in roles {
            self.written
                .extend(land(rel)?.map(|(at, rel)| (at, role, rel)));
        }
        if let Some(kept) = kept.as_deref() {
            self.kept.extend(land(kept)?);
        }
        Ok(())
    }

    /// The first target that breaks a rule of [`preflight_keeping_unrequested`].
    fn clash(&self, config: Option<&Path>) -> Option<&Path> {
        self.under_config(config)
            .or_else(|| self.crossed())
            .or_else(|| self.overwritten())
    }

    fn under_config(&self, config: Option<&Path>) -> Option<&Path> {
        let config = config?;
        let written = self.written.iter().map(|(at, _, rel)| (at, rel));
        let kept = self.kept.iter().map(|(at, rel)| (at, rel));
        written
            .chain(kept)
            .find(|(at, _)| at.starts_with(config))
            .map(|(_, rel)| rel.as_path())
    }

    fn crossed(&self) -> Option<&Path> {
        let clashes = |at: &PathBuf, role: Role| {
            self.written.iter().any(|(other, other_role, _)| {
                (at != other && at.starts_with(other)) || (at == other && role != *other_role)
            })
        };
        self.written
            .iter()
            .find(|(at, role, _)| clashes(at, *role))
            .map(|(_, _, rel)| rel.as_path())
    }

    fn overwritten(&self) -> Option<&Path> {
        self.kept
            .iter()
            .find(|(at, _)| self.written.iter().any(|(other, _, _)| other == at))
            .map(|(_, rel)| rel.as_path())
    }
}

/// Check, before any write, that [`install_keeping_unrequested`] can run for each of `runs`
/// in order after `config` is published, so a refusal leaves the config and every
/// harness's files unwritten.
///
/// Each run gets the checks its install makes first. A run whose project directory does not
/// exist yet has no file to check, so only its targets as spelled are compared. Every
/// steering file a harness could pick counts as written: for Codex both `AGENTS.override.md`
/// and `AGENTS.md`, since an earlier run can give the override text. Across the runs and the
/// config, every target is compared by where a write to it lands, links followed, also a
/// dangling link or one that leaves the project, so a file that an earlier step creates
/// counts. Names equal under Unicode full case folding count as one, on every file system,
/// and a name that is not UTF-8 is compared as its bytes:
/// - `config` is no target and no directory above one;
/// - no written target lies below another;
/// - one file is not both a steering file and a managed file;
/// - a kept file is no written target.
///
/// Every check reads the tree as it is now. Each install checks its own targets again
/// before it writes.
///
/// # Errors
/// As [`install_keeping_unrequested`] for each run, `UnsafeTarget` for a target that
/// breaks a rule above, and `Io` for a lookup that fails for any reason but a missing name,
/// such as a path longer than `PATH_MAX`, since the name may still be a link.
pub fn preflight_keeping_unrequested(config: &Path, runs: &[Options]) -> Result<(), AgentsError> {
    let mut landings = Landings::default();
    for opts in runs {
        landings.add(opts)?;
    }
    let config_key = landing::key(config).map_err(|e| AgentsError::io_named(config, e))?;
    match landings.clash(config_key.as_deref()) {
        Some(rel) => Err(AgentsError::UnsafeTarget(rel.display().to_string())),
        None => Ok(()),
    }
}
