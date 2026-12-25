//! The plan of `slopvac init`: every file it writes, resolved and checked as one set before
//! the first write, and the install that follows that plan.
//!
//! Init writes a config file and, for each harness, a steering file and a skill. The plan
//! resolves each destination through every link, the way the writes follow them, and a
//! destination with no file yet up to its nearest existing ancestor (the rest of its path
//! is plain names). It then refuses a plan where two destinations of different roles are one
//! file, or where one destination lies under another, which must stay a regular file. Two
//! harnesses may share a steering file, such as `AGENTS.md`, or a skill, since each harness
//! writes the same text there; any other shared destination is refused. Names are
//! compared case-folded, so a filesystem that folds case is covered; on one that does not,
//! two names that differ only in case are refused as well, which errs on writing nothing.
//!
//! Codex reads a non-empty `AGENTS.override.md` instead of `AGENTS.md`, and init's own writes
//! can give that file text: publishing it as the config, or a harness file that resolves to
//! it. So Codex is planned against the tree as init leaves it.
//!
//! The install then writes the destinations of the plan, not ones looked up again. Before a
//! harness writes, each of its destinations must still resolve as planned; a change by another
//! writer since the plan fails that harness, and the files written before it stay.

use std::path::{Path, PathBuf};

use crate::error::AgentsError;
use crate::fsx::Project;
use crate::harness::{self, Harness};
use crate::setup::{self, Options, Outcome, Paths, Unrequested};

/// What a destination of an init run is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The `slopvac.toml` that init publishes.
    Config,
    /// A harness steering file, which takes a marked block.
    Steering,
    /// A harness skill file, written whole.
    Skill,
    /// A harness reviewer agent file, written whole.
    Agent,
}

/// One file of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// The harness that writes it; `None` for the config.
    pub harness: Option<&'static str>,
    /// What the file is for.
    pub role: Role,
    /// The path as the harness or the user names it, relative to the project.
    pub path: PathBuf,
    /// The path a write reaches, relative to the project, with no link left in it.
    pub resolved: PathBuf,
}

/// Why the files of an init run cannot all be written.
#[derive(Debug)]
pub enum PlanError {
    /// `first` and `second` are one file but have different roles.
    Same {
        /// The destination planned first.
        first: Box<Destination>,
        /// The destination planned later.
        second: Box<Destination>,
    },
    /// `inside` lies under `file`, which ends as a regular file.
    Under {
        /// The destination that must stay a file.
        file: Box<Destination>,
        /// The destination that needs it as a directory.
        inside: Box<Destination>,
    },
    /// A harness refused before any write, as `setup` refuses it.
    Setup(AgentsError),
}

impl From<AgentsError> for PlanError {
    fn from(e: AgentsError) -> Self {
        Self::Setup(e)
    }
}

/// The config file of an init run.
#[derive(Debug, Clone, Copy)]
pub struct Config<'a> {
    /// The file name in the project directory. It is no link: `init` refuses one there.
    pub name: &'a Path,
    /// Whether publishing writes the file (it is missing, or `--force` is set).
    pub written: bool,
}

/// The checked plan of one harness.
#[derive(Debug)]
pub struct HarnessPlan {
    opts: Options,
    harness: Harness,
    paths: Paths,
    /// Every path the harness writes, with the path it resolved to.
    resolved: Vec<(PathBuf, PathBuf)>,
}

impl HarnessPlan {
    /// The harness name.
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.harness.name
    }
}

/// The checked plan of an init run: one entry per harness, in the order given.
#[derive(Debug)]
pub struct InitPlan {
    /// The per-harness plans.
    pub harnesses: Vec<HarnessPlan>,
}

/// The case-folded components of `path`.
fn folded(path: &Path) -> Vec<String> {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect()
}

/// Where a write to `rel` lands: resolved in `project`, or as named when the project does
/// not exist yet, since then no link can lie on the path.
fn resolved(project: Option<&Project>, rel: &Path) -> Result<PathBuf, AgentsError> {
    project.map_or_else(|| Ok(rel.to_owned()), |p| p.resolve(rel))
}

/// The first pair of `all` that cannot both be written, as [`PlanError`] describes.
fn conflict(all: &[Destination]) -> Option<PlanError> {
    let keys: Vec<_> = all.iter().map(|d| folded(&d.resolved)).collect();
    for (i, a) in keys.iter().enumerate() {
        for (j, b) in keys.iter().enumerate().skip(i + 1) {
            let (first, second) = (Box::new(all[i].clone()), Box::new(all[j].clone()));
            if a == b {
                // Only a steering file or a skill takes the same text from every harness.
                if first.role != second.role || !matches!(first.role, Role::Steering | Role::Skill)
                {
                    return Some(PlanError::Same { first, second });
                }
            } else if b.starts_with(a) {
                return Some(PlanError::Under {
                    file: first,
                    inside: second,
                });
            } else if a.starts_with(b) {
                return Some(PlanError::Under {
                    file: second,
                    inside: first,
                });
            }
        }
    }
    None
}

/// The steering, skill and agent files of `harness`, where `override_nonempty` says whether
/// `AGENTS.override.md` holds text once init has written its files.
fn chosen_paths(harness: &Harness, override_nonempty: bool) -> Result<Paths, AgentsError> {
    let steering = harness.steering_given(override_nonempty)?;
    Ok((steering, harness.skill_path()?, harness.agent_path()?))
}

/// Whether `AGENTS.override.md` holds text after init writes `planned` (the config first,
/// then the files of every harness that does not read the override), so Codex is planned
/// against the tree it reads afterwards, not the one before init. The override gets text
/// when it is the config that publishing writes, or when a planned file resolves to it;
/// otherwise it keeps what it holds now.
fn override_nonempty_after(
    project: Option<&Project>,
    config: Config<'_>,
    planned: &[Destination],
) -> Result<bool, AgentsError> {
    let over = harness::override_path()?;
    let key = folded(&resolved(project, &over)?);
    let written_by_init = planned
        .iter()
        .filter(|d| d.role != Role::Config || config.written)
        .any(|d| folded(&d.resolved) == key);
    if written_by_init {
        return Ok(true);
    }
    Ok(match project {
        Some(p) => p.read(&over)?.is_some_and(|b| !b.trim_ascii().is_empty()),
        None => false,
    })
}

/// The files a [`Unrequested::Keep`] install of `opts` writes: the steering file, the skill
/// unless `no_skill`, and the agent file when `agent`.
fn written(opts: &Options, paths: &Paths) -> Vec<(Role, PathBuf)> {
    let (steering, skill, agent) = paths;
    let mut out = vec![(Role::Steering, steering.clone())];
    out.extend(
        skill
            .iter()
            .filter(|_| !opts.no_skill)
            .map(|s| (Role::Skill, s.clone())),
    );
    out.extend(
        agent
            .iter()
            .filter(|_| opts.agent)
            .map(|a| (Role::Agent, a.clone())),
    );
    out
}

/// The plan of `harness` for `opts`, with `override_nonempty` as
/// [`override_nonempty_after`] gives it; each file it writes is added to `all`.
fn harness_plan(
    opts: &Options,
    harness: Harness,
    override_nonempty: bool,
    project: Option<&Project>,
    all: &mut Vec<Destination>,
) -> Result<HarnessPlan, AgentsError> {
    let paths = chosen_paths(&harness, override_nonempty)?;
    let mut resolved_paths = Vec::new();
    for (role, path) in written(opts, &paths) {
        let to = resolved(project, &path)?;
        all.push(Destination {
            harness: Some(harness.name),
            role,
            path: path.clone(),
            resolved: to.clone(),
        });
        resolved_paths.push((path, to));
    }
    Ok(HarnessPlan {
        opts: opts.clone(),
        harness,
        paths,
        resolved: resolved_paths,
    })
}

/// Plan the harnesses of `harnesses` in the project `root`, next to `config`, and check every
/// file of the run before any write. A refusal here writes nothing.
///
/// # Errors
/// [`PlanError::Same`] or [`PlanError::Under`] for a layout that cannot be written, and
/// [`PlanError::Setup`] for a refusal that `setup` makes before its first write.
pub fn plan(root: &Path, config: Config<'_>, harnesses: &[Options]) -> Result<InitPlan, PlanError> {
    let project = if root.is_dir() {
        Some(Project::open(root)?)
    } else {
        None
    };
    let mut all = vec![Destination {
        harness: None,
        role: Role::Config,
        path: config.name.to_owned(),
        resolved: config.name.to_owned(),
    }];
    if harnesses.iter().any(|o| o.list || o.remove || o.check) {
        return Err(
            AgentsError::usage(crate::messages::AgentsPhrase::InstallFlags.as_static()).into(),
        );
    }
    // A harness that reads the override is planned after every other file is, since those
    // writes decide what the override holds.
    let mut plans: Vec<(usize, HarnessPlan)> = Vec::new();
    for reads_override in [false, true] {
        for (index, opts) in harnesses.iter().enumerate() {
            let harness = setup::checked(opts)?;
            if harness.reads_override() != reads_override {
                continue;
            }
            let nonempty =
                reads_override && override_nonempty_after(project.as_ref(), config, &all)?;
            plans.push((
                index,
                harness_plan(opts, harness, nonempty, project.as_ref(), &mut all)?,
            ));
        }
    }
    plans.sort_by_key(|(index, _)| *index);
    let plans: Vec<HarnessPlan> = plans.into_iter().map(|(_, plan)| plan).collect();
    if let Some(e) = conflict(&all) {
        return Err(e);
    }
    if project.is_some() {
        for h in &plans {
            let p = setup::plan_at(&h.opts, h.harness, Project::open(root)?, h.paths.clone());
            setup::preflight_install(&p, Unrequested::Keep)?;
        }
    }
    Ok(InitPlan { harnesses: plans })
}

/// Install `plan` as [`setup::install_keeping_unrequested`] would, to the files it planned.
///
/// # Errors
/// As [`setup::install_keeping_unrequested`]; [`AgentsError::Conflict`] when a planned file
/// no longer resolves as planned.
pub fn install(plan: &HarnessPlan) -> Result<Outcome, AgentsError> {
    let project = Project::open(&plan.opts.root)?;
    for (path, to) in &plan.resolved {
        if project.resolve(path)? != *to {
            return Err(AgentsError::Conflict(path.clone()));
        }
    }
    let p = setup::plan_at(&plan.opts, plan.harness, project, plan.paths.clone());
    setup::install(&p, Unrequested::Keep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn destinations(files: &[(Option<&'static str>, Role, &str)]) -> Vec<Destination> {
        files
            .iter()
            .map(|(harness, role, f)| Destination {
                harness: *harness,
                role: *role,
                path: PathBuf::from(f),
                resolved: PathBuf::from(f),
            })
            .collect()
    }

    #[test]
    fn two_harnesses_may_share_a_file_of_one_role() {
        let all = destinations(&[
            (None, Role::Config, "slopvac.toml"),
            (Some("agents"), Role::Steering, "AGENTS.md"),
            (Some("codex"), Role::Steering, "AGENTS.md"),
            (
                Some("agents"),
                Role::Skill,
                ".agents/skills/slopvac-prose/SKILL.md",
            ),
            (
                Some("codex"),
                Role::Skill,
                ".agents/skills/slopvac-prose/SKILL.md",
            ),
        ]);
        assert!(conflict(&all).is_none());
    }

    #[test]
    fn a_file_that_another_needs_as_a_directory_conflicts_in_any_case() {
        for config in [".omp", ".OMP"] {
            let all = destinations(&[
                (None, Role::Config, config),
                (Some("omp"), Role::Steering, ".omp/AGENTS.md"),
            ]);
            let Some(PlanError::Under { file, inside }) = conflict(&all) else {
                panic!("{config}: no Under conflict");
            };
            assert_eq!((file.role, inside.harness), (Role::Config, Some("omp")));
        }
    }

    #[test]
    fn one_file_of_two_roles_conflicts_in_any_case() {
        for (role, path) in [
            (Role::Config, "agents.md"),
            (Role::Skill, "AGENTS.md"),
            (Role::Config, "AGENTS.md"),
        ] {
            let all = destinations(&[
                (Some("agents"), Role::Steering, "AGENTS.md"),
                (Some("omp"), role, path),
            ]);
            let Some(PlanError::Same { first, second }) = conflict(&all) else {
                panic!("{path}: no Same conflict");
            };
            assert_eq!((first.role, second.role), (Role::Steering, role));
        }
    }

    /// Reviewer agent files differ by harness dialect, so two that are one file conflict.
    #[test]
    fn two_agent_files_that_are_one_file_conflict() {
        let all = destinations(&[
            (Some("claude"), Role::Agent, "reviewer.md"),
            (Some("opencode"), Role::Agent, "reviewer.md"),
        ]);
        let Some(PlanError::Same { first, second }) = conflict(&all) else {
            panic!("no Same conflict");
        };
        assert_eq!(
            (first.harness, second.harness),
            (Some("claude"), Some("opencode"))
        );
    }
}
