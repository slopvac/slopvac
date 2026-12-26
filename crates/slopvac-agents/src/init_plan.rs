//! The plan of `slopvac init`: every file it writes, resolved and checked as one set before
//! the first write, and the install that follows that plan.
//!
//! Init writes a config file and, for each harness, a steering file and a skill. The plan
//! resolves each destination through every link, the way the writes follow them, and a
//! destination with no file yet up to its nearest existing ancestor (the rest of its path
//! is plain names). A skill that `--no-skills` keeps is in the plan too, though it is not
//! written. The plan then refuses a layout where two destinations of different roles are one
//! file, or where one destination lies under another, which must stay a regular file. Two
//! harnesses may share a steering file, such as `AGENTS.md`, or a skill, since each harness
//! writes the same text there; any other shared destination is refused. Names are
//! compared case-folded, so a filesystem that folds case is covered; on one that does not,
//! two names that differ only in case are refused as well, which errs on writing nothing.
//!
//! A symlink with a missing target on the way to any file a harness writes, keeps or reads
//! is refused. It names no file now and the file one of init's own writes creates, so the
//! plan could not tell which file each harness ends up with. A link whose target exists is
//! followed like any other path. A link out of the project, absolute or climbing, is
//! followed outside it for this check only, as setup's check of a kept skill follows it, and
//! is refused when its missing target lies in the project; writes stay confined to it.
//!
//! Codex reads a non-empty `AGENTS.override.md` instead of `AGENTS.md`, and init's own writes
//! can give that file text: publishing it as the config, or a harness file that resolves to
//! it. So Codex is planned against the tree as init leaves it, and whether a planned file is
//! the override is decided by the files themselves: by identity when both exist, so a
//! case-sensitive filesystem keeps `agents.override.md` apart. This departs from installing
//! the harnesses one by one in the order given: with `CLAUDE.md` linked to an existing, empty
//! override, `--harness codex --harness claude` puts both blocks in the override, which
//! Claude fills, and leaves `AGENTS.md` as it was, where Codex alone wrote its block before.
//!
//! The install then writes the destinations of the plan, not ones looked up again. Before a
//! harness writes, each of its destinations must still resolve as planned, and setup gets the
//! resolved paths, so a link changed after that check is not followed again. This is no
//! atomicity against another writer: setup still opens each resolved path, so a directory
//! swapped on it after the check can fail the write or move it to another file in the
//! project, and the files written before it stay.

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
    /// Whether init writes the file. A skill that `--no-skills` keeps is not written, but it
    /// is still compared with the files that are.
    pub written: bool,
    /// Whether no file is at `resolved` now. Only a kept skill reads it: a missing one may lie
    /// under another destination, since neither init nor setup needs that one as a directory.
    pub missing: bool,
}

impl Destination {
    /// Whether every ancestor of the file must stay a directory: it is written, or it exists.
    fn needs_its_parents(&self) -> bool {
        self.written || !self.missing
    }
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
    /// `link`, on the way to `path` of a harness, is a symlink whose target is missing, so
    /// where a write lands, and what the harness reads afterwards, depends on the order of
    /// the writes.
    Dangling {
        /// The symlink, relative to the project.
        link: PathBuf,
        /// The harness file whose path it lies on, relative to the project.
        path: PathBuf,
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

/// The first pair of `all` that cannot both be written, as [`PlanError`] describes. A missing
/// kept skill under another destination is no conflict: nothing writes it, so nothing needs
/// that destination as a directory.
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
            } else if b.starts_with(a) && all[j].needs_its_parents() {
                return Some(PlanError::Under {
                    file: first,
                    inside: second,
                });
            } else if a.starts_with(b) && all[i].needs_its_parents() {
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
    let over = resolved(project, &harness::override_path()?)?;
    for d in planned
        .iter()
        .filter(|d| d.written && (d.role != Role::Config || config.written))
    {
        if one_file(project, &over, &d.resolved)? {
            return Ok(true);
        }
    }
    Ok(match project {
        Some(p) => p.read(&over)?.is_some_and(|b| !b.trim_ascii().is_empty()),
        None => false,
    })
}

/// Whether the resolved paths `first` and `second` name one file on the filesystem as it is, not by
/// a conservative key: two existing files by their identity, so a case-insensitive
/// filesystem matches two spellings and a case-sensitive one keeps them apart. Two missing
/// files that differ only in case count as one, which the case check in [`conflict`] then
/// refuses, and so does a project directory that does not exist yet.
fn one_file(project: Option<&Project>, first: &Path, second: &Path) -> Result<bool, AgentsError> {
    if folded(first) != folded(second) {
        return Ok(false);
    }
    let Some(project) = project else {
        return Ok(true);
    };
    let ids = (
        project.retained_identity(first)?,
        project.retained_identity(second)?,
    );
    Ok(match ids {
        (Some(one), Some(other)) => one == other,
        (None, None) => true,
        _ => false,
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
            written: true,
            missing: false,
        });
        resolved_paths.push((path, to));
    }
    // A kept skill is not written, but a planned write must not make it another file's
    // alias. One that resolves out of the project, or loops, is no file the plan writes.
    if let Some(kept) = paths.1.as_ref().filter(|_| opts.no_skill) {
        match resolved(project, kept) {
            Ok(to) => all.push(Destination {
                harness: Some(harness.name),
                role: Role::Skill,
                path: kept.clone(),
                missing: match project {
                    // A path that cannot be examined, such as a loop, counts as present.
                    Some(p) => p.retained_identity(&to).is_ok_and(|id| id.is_none()),
                    None => true,
                },
                resolved: to,
                written: false,
            }),
            Err(AgentsError::UnsafeTarget(_)) => {}
            // Under a regular file the kept skill names no file, so no write can reach it.
            Err(e) if crate::fsx::under_a_file(&e) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(HarnessPlan {
        opts: opts.clone(),
        harness,
        paths,
        resolved: resolved_paths,
    })
}

/// Refuse a symlink with a missing target on the way to any file a harness of `plans`
/// writes, keeps or reads: its steering file (for Codex both `AGENTS.md` and
/// `AGENTS.override.md`), its skill and its reviewer agent file. Such a link names no file
/// now and the file one of init's own writes creates, so no check of the tree before init
/// can tell which file each harness ends up with.
fn refuse_dangling(project: &Project, plans: &[HarnessPlan]) -> Result<(), PlanError> {
    for h in plans {
        let mut paths = vec![h.harness.steering_given(false)?];
        if h.harness.reads_override() {
            paths.push(harness::override_path()?);
        }
        paths.extend(h.harness.skill_path()?);
        paths.extend(h.harness.agent_path()?);
        for path in paths {
            if let Some(link) = project.dangling_link(&path)? {
                return Err(PlanError::Dangling { link, path });
            }
        }
    }
    Ok(())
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
        written: true,
        missing: false,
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
    check(root, project.as_ref(), &all, &plans)?;
    Ok(InitPlan { harnesses: plans })
}

/// Check the destinations `all` of `plans` in `project` (rooted at `root`) before any
/// write: their layout, the links on their paths and every refusal of `setup`.
fn check(
    root: &Path,
    project: Option<&Project>,
    all: &[Destination],
    plans: &[HarnessPlan],
) -> Result<(), PlanError> {
    if let Some(e) = conflict(all) {
        return Err(e);
    }
    let Some(project) = project else {
        return Ok(());
    };
    refuse_dangling(project, plans)?;
    for h in plans {
        let p = setup::plan_at(&h.opts, h.harness, Project::open(root)?, h.paths.clone());
        setup::preflight_install(&p, Unrequested::Keep)?;
    }
    Ok(())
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
    install_checked(plan, project)
}

/// Install `plan` in `project` once its destinations are checked: setup gets the resolved
/// paths, so a link changed after the check is not followed again to another file, and
/// reports each file by the name the harness gives it.
fn install_checked(plan: &HarnessPlan, project: Project) -> Result<Outcome, AgentsError> {
    let to = |path: &PathBuf| {
        plan.resolved
            .iter()
            .find(|(named, _)| named == path)
            .map_or_else(|| path.clone(), |(_, to)| to.clone())
    };
    let (steering, skill, agent) = &plan.paths;
    let paths = (to(steering), skill.as_ref().map(to), agent.as_ref().map(to));
    let names = plan
        .resolved
        .iter()
        .map(|(named, to)| (to.clone(), named.clone()))
        .collect();
    let p = setup::plan_at(&plan.opts, plan.harness, project, paths).named(names);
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
                written: true,
                missing: false,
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

    /// A kept skill is not written: a missing one may lie under the config, an existing one
    /// may not, since the config would then have to replace a directory.
    #[test]
    fn only_a_missing_kept_skill_may_lie_under_another_destination() {
        for (missing, conflicts) in [(true, false), (false, true)] {
            let mut all = destinations(&[
                (None, Role::Config, ".agents"),
                (
                    Some("agents"),
                    Role::Skill,
                    ".agents/skills/slopvac-prose/SKILL.md",
                ),
            ]);
            all[1].written = false;
            all[1].missing = missing;
            assert_eq!(
                matches!(conflict(&all), Some(PlanError::Under { .. })),
                conflicts,
                "missing: {missing}"
            );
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

    /// The install writes the file it checked: a link retargeted after the check is not
    /// followed again to another file in the project.
    #[cfg(unix)]
    #[test]
    fn an_install_writes_the_checked_file_after_its_link_moves()
    -> Result<(), Box<dyn std::error::Error>> {
        let work = tempfile::tempdir()?;
        let root = work.path();
        std::fs::write(root.join("a.md"), "# a\n")?;
        std::fs::write(root.join("b.md"), "# b\n")?;
        std::os::unix::fs::symlink("a.md", root.join("AGENTS.md"))?;
        let opts = Options {
            harness: Some("agents".to_owned()),
            list: false,
            remove: false,
            check: false,
            root: root.to_owned(),
            block: crate::content::BlockKind::Standard,
            no_skill: true,
            agent: false,
            reviewer_model: None,
        };
        let config = Config {
            name: Path::new("slopvac.toml"),
            written: true,
        };
        let planned = plan(root, config, &[opts]).map_err(|e| format!("{e:?}"))?;
        let [harness] = planned.harnesses.as_slice() else {
            return Err("one harness planned".into());
        };
        std::fs::remove_file(root.join("AGENTS.md"))?;
        std::os::unix::fs::symlink("b.md", root.join("AGENTS.md"))?;
        let outcome = install_checked(harness, Project::open(root)?)?;
        assert_eq!(std::fs::read_to_string(root.join("b.md"))?, "# b\n");
        let a = std::fs::read_to_string(root.join("a.md"))?;
        assert!(a.starts_with("# a\n") && a.contains("slopvac:begin"), "{a}");
        let shown: Vec<_> = outcome.files.iter().map(|f| f.path.clone()).collect();
        assert_eq!(shown, [root.join("AGENTS.md").display().to_string()]);
        Ok(())
    }
}
