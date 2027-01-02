//! Planning and previewing a migration.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use similar::TextDiff;
use slopvac_config::LoadedConfig;
use slopvac_engine::discover::FileKind;
use toml_edit::{DocumentMut, Item, RawString, Table, Value};

use crate::above::configs_above;
use crate::blocklist::{self, Planned};
use crate::capped::{Blockers, Capped, Listed};
use crate::config::{
    AboveScope, Bounds, check_loads, load_scope, load_scope_text, migrate_config_in,
};
use crate::directives::before_directives;
use crate::limits::{Budget, Kind, Limits};
use crate::messages::{self, MigratePhrase, MigrateText};
use crate::nesting::Refusal;
use crate::provenance::{KeyLines, KeyPath, key_lines};
use crate::walk::{Dir, Tree, capped_by_home, discover, enclosing_dirs, extend};
use crate::{Dropped, Error, Options, RenameTable, rewrite_directives, rewrite_steering};

/// Where `apply` keeps backups, relative to the project root. Each run writes its own
/// directory below it, named for its UTC start time, such as `20261120T064000Z`.
pub const BACKUP_DIR: &str = ".slopvac/migrate-backup";
/// The project's slopvac directory, the first component of [`BACKUP_DIR`].
pub(crate) const PROJECT_DIR: &str = ".slopvac";
/// The directory below [`PROJECT_DIR`] that holds the backups, the last component of
/// [`BACKUP_DIR`].
pub(crate) const BACKUPS_NAME: &str = "migrate-backup";

/// What a change does to its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    /// Create or overwrite the file.
    Write,
    /// Delete the file.
    Delete,
}

/// One file edit, with the path relative to the project root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The file.
    pub path: PathBuf,
    /// Write or delete.
    pub kind: ChangeKind,
    /// The text on disk now, if the file exists.
    pub old: Option<String>,
    /// The text to write. `None` for a delete.
    pub new: Option<String>,
}

/// Every edit a migration makes, plus what it found worth saying.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// File edits in the order `apply` performs them.
    pub changes: Vec<Change>,
    /// Config changes that are more than a plain copy.
    pub notes: Vec<String>,
    /// Things the user should check, such as a malformed steering block.
    pub warnings: Vec<String>,
    /// What each 2.x file meant, in 3.0 terms, keyed by its path relative to the project
    /// root. The before side of the lint reads these in place of the 2.x files. For a config
    /// it is the `--preserve-behavior` rewrite at `slopvac.toml`. For a Markdown document
    /// whose `slopvac-allow` directives change, it is the document with only those
    /// directives rewritten, so a directive 2.x accepts holds on the before side too. A
    /// directive of a removed rule becomes an empty comment there, which keeps the block
    /// structure of the document.
    ///
    /// The rewrite reproduces the 2.x levels except in the known limit of
    /// `docs/contract/profiles.md`, section 4: when a block without `profile` that authors a
    /// category matches a file that a profile override also matches, three rule defaults can
    /// differ from 2.x. There the before side is approximate.
    pub before: Vec<(PathBuf, String)>,
    /// The configs, named as in diagnostics, whose 2.x settings the `--preserve-behavior`
    /// rewrite could not reproduce, such as one with an override glob outside its grammar.
    /// The before side takes the plain rewrite for each, so the comparison is incomplete
    /// there, and [`Plan::warnings`] says why.
    pub approximate: Vec<String>,
    /// The Markdown and MDX documents the migration reads, relative to the project root, in
    /// walk order: every document of the walk that neither the `exclude` list of its nearest
    /// config nor that of a config under the root that encloses it excludes, as `slopvac lint`
    /// selects them under the migrated configs. The plan rewrites only these, and the
    /// comparison lints only these ([`crate::Linter::lint_selected`]), so an excluded document
    /// is never read.
    pub documents: Vec<PathBuf>,
}

impl Plan {
    /// True when nothing needs to change.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// The new text for each written file, for linting the migrated tree.
    #[must_use]
    pub fn overlay(&self, root: &Path) -> Vec<(PathBuf, String)> {
        self.changes
            .iter()
            .filter_map(|c| Some((root.join(&c.path), c.new.clone()?)))
            .collect()
    }

    /// The 3.0 meaning of each 2.x config and directive ([`Plan::before`]), for linting the
    /// project as it is.
    #[must_use]
    pub fn before_overlay(&self, root: &Path) -> Vec<(PathBuf, String)> {
        self.before
            .iter()
            .map(|(path, text)| (root.join(path), text.clone()))
            .collect()
    }
}

/// What planning collects: the edits, and the bounded notes and warnings.
struct Sink {
    changes: Vec<Change>,
    notes: Capped,
    warnings: Capped,
    /// Blocklists already planned, so a file two settings share is planned once.
    blocklists: BTreeSet<PathBuf>,
    /// The 3.0 meaning of each 2.x config and directive, for the before side of the lint.
    before: Vec<(PathBuf, String)>,
    /// The configs whose before side is approximate.
    approximate: Vec<String>,
    /// The 3.0 config of each directory that holds a 2.x or 3.0 config, for its effective
    /// `exclude` list: the migrated config for a 2.x one. `None` when no 3.0 config could be
    /// built or loaded there, so nothing under it is excluded.
    scopes: BTreeMap<PathBuf, Option<LoadedConfig>>,
    /// The documents the plan reads.
    documents: Vec<PathBuf>,
    /// The migration root, as given.
    root: PathBuf,
    /// The home directory in the form of the root, when it lies at or below the root: where a
    /// document's config lookup ends, as for lint.
    ceiling: Option<PathBuf>,
}

/// Plan the migration of the project under `root`.
///
/// `steering` is the 3.0 managed block, as `slopvac setup` writes it. Reads only. Every unrepresentable setting across all files comes back together in
/// [`Error::Dropped`].
///
/// # Errors
/// A setting 3.0 cannot represent, or a file that is unreadable, not UTF-8, over its size
/// cap, a malformed `pyproject.toml`, or over the default per-run [`Limits`]. A migrated
/// config that the 3.0 loader refuses is [`Error::InvalidOutput`].
pub fn plan(
    root: &Path,
    renames: &RenameTable,
    options: Options,
    steering: &str,
) -> Result<Plan, Error> {
    plan_with_limits(root, renames, options, steering, Limits::default())
}

/// Like [`plan`], with explicit per-run `limits`.
///
/// # Errors
/// As [`plan`]; reading more files or bytes than `limits` allow is [`Error::RunLimit`].
pub fn plan_with_limits(
    root: &Path,
    renames: &RenameTable,
    options: Options,
    steering: &str,
    limits: Limits,
) -> Result<Plan, Error> {
    plan_in_home(
        root,
        renames,
        options,
        steering,
        limits,
        slopvac_config::discover::home_ceiling().as_deref(),
    )
}

/// Like [`plan_with_limits`], with `home` as the canonical home directory where every config
/// lookup ends, in place of the one `HOME` names, for a caller that cannot set the
/// environment of its process. `None` means no ceiling.
///
/// # Errors
/// As [`plan`].
pub fn plan_in_home(
    root: &Path,
    renames: &RenameTable,
    options: Options,
    steering: &str,
    limits: Limits,
    home: Option<&Path>,
) -> Result<Plan, Error> {
    let mut budget = Budget::new(limits);
    let mut sink = Sink {
        changes: Vec::new(),
        notes: Capped::new(Listed::Notes),
        warnings: Capped::new(Listed::Warnings),
        blocklists: BTreeSet::new(),
        before: Vec::new(),
        approximate: Vec::new(),
        scopes: BTreeMap::new(),
        documents: Vec::new(),
        root: root.to_owned(),
        ceiling: None,
    };
    let mut dropped = Blockers::default();
    let mut tree = discover(root, &mut budget, &mut sink.warnings)?;
    let bounds = Bounds::of(std::fs::canonicalize(root).unwrap_or_else(|_| root.to_owned()));
    sink.ceiling = home
        .and_then(|h| h.strip_prefix(&bounds.base).ok())
        .map(|rel| root.join(rel));
    // The config above the root, loaded only when a document or a held directory has no
    // nearer config.
    let mut above = Above::Unsearched;
    plan_tree(
        root,
        &mut tree,
        (renames, options, &bounds, home),
        (&mut above, &mut budget, &mut sink, &mut dropped),
    )?;
    for (doc, kind) in &tree.docs {
        sink.refuse_linked_config(root, doc)?;
        if !sink.capped(doc) && matches!(above, Above::Unsearched) {
            above = scope_above(&bounds, home, &mut budget)?;
        }
        // The nearest config above the root that nests too deep stops the plan only for a
        // document whose nearest config it is; lint skips it when it encloses a nearer one.
        if sink.nearest(doc).is_none()
            && !sink.capped(doc)
            && let Above::Searched { too_deep, .. } = &mut above
            && let Some(refusal) = too_deep.take()
        {
            return Err(refusal);
        }
        let nearest = select_config(&sink, doc, &above);
        if is_excluded(root, &bounds.base, nearest, doc)
            || sink.enclosing_excludes(root, &bounds.base, doc)
            || (!sink.capped(doc) && above.excludes(root, &bounds.base, doc))
        {
            continue;
        }
        sink.documents.push(rel(root, doc));
        plan_document(
            root,
            doc,
            kind,
            renames,
            steering,
            &mut budget,
            &mut sink,
            &mut dropped,
        )?;
    }
    let plan = Plan {
        changes: sink.changes,
        notes: sink.notes.finish(),
        warnings: sink.warnings.finish(),
        before: sink.before,
        approximate: sink.approximate,
        documents: sink.documents,
    };
    let dropped = dropped.finish();
    if dropped.is_empty() {
        Ok(plan)
    } else {
        Err(Error::Dropped(dropped))
    }
}

/// Plan every directory of `tree`. A config that a directory holds can re-include a built-in
/// directory, and what that directory holds can re-include another: plan each directory once,
/// then decide each held directory once, opening those their configs re-include, until none is
/// left to decide. Every directory above a held one was walked before it was held, so its
/// config is planned before the decision.
fn plan_tree(
    root: &Path,
    tree: &mut Tree,
    (renames, options, bounds, home): (&RenameTable, Options, &Bounds, Option<&Path>),
    (above, budget, sink, dropped): (&mut Above, &mut Budget, &mut Sink, &mut Blockers),
) -> Result<(), Error> {
    let (mut planned, mut decided) = (0, 0);
    loop {
        for dir in &tree.dirs[planned..] {
            plan_dir(root, dir, renames, options, bounds, budget, sink, dropped)?;
        }
        planned = tree.dirs.len();
        let held = tree.held.len();
        if decided == held {
            return Ok(());
        }
        for i in decided..held {
            let dir = tree.held[i].clone();
            #[cfg(test)]
            crate::walk::held_checked();
            if sink.reincludes(bounds, home, above, budget, root, &dir)? {
                extend(root, &dir, budget, &mut sink.warnings, tree)?;
            }
        }
        decided = held;
    }
}

/// The config that applies to `doc`: the nearest one at or below the root, up to the home
/// directory, else the nearest one above the root. A lookup that ends at the home directory
/// finds none above the root, as for lint (`docs/contract/config.md`, section 2).
fn select_config<'a>(sink: &'a Sink, doc: &Path, above: &'a Above) -> Option<&'a LoadedConfig> {
    if let Some(found) = sink.nearest(doc) {
        return found.as_ref();
    }
    if sink.capped(doc) {
        return None;
    }
    match above {
        Above::Searched { configs, .. } => configs.first().and_then(Option::as_ref),
        Above::Unsearched => None,
    }
}

/// The configs above the root, nearest first, loaded on the first document that is not capped
/// by the home directory. A config that could not be loaded is `None`.
enum Above {
    Unsearched,
    Searched {
        configs: Vec<Option<LoadedConfig>>,
        /// Whether a 2.x config source ended the search, as
        /// [`crate::above::Ancestors::ended_by_legacy`] says.
        ended_by_legacy: bool,
        /// The refusal of the nearest config when its own text nests too deep, for the first
        /// document whose nearest config it is.
        too_deep: Option<Error>,
    },
}

impl Above {
    /// Whether the `exclude` of a config above the root leaves `doc` out, as lint decides
    /// (`docs/contract/config.md`, section 2, rule 8). The configs are read and not migrated.
    fn excludes(&self, root: &Path, base: &Path, doc: &Path) -> bool {
        match self {
            Self::Searched { configs, .. } => configs
                .iter()
                .any(|config| is_excluded(root, base, config.as_ref(), doc)),
            Self::Unsearched => false,
        }
    }
}

/// The configs that `slopvac lint` finds above the canonical migration root, nearest first, as
/// [`configs_above`] finds and reads them. One that cannot be read or loaded is `None`, and so
/// is one whose own text nests too deep, which only the nearest one keeps as its refusal.
///
/// # Errors
/// Those of [`configs_above`], and of [`load_scope_text`].
fn scope_above(bounds: &Bounds, home: Option<&Path>, budget: &mut Budget) -> Result<Above, Error> {
    let mut configs = Vec::new();
    let mut too_deep = None;
    let found = configs_above(bounds, home, budget)?;
    for (i, found) in found.configs.into_iter().enumerate() {
        let loaded = match found.text {
            Ok(text) => load_scope_text(&found.dir.join("slopvac.toml"), &text, bounds, budget)?,
            Err(_) => AboveScope::Loaded(None),
        };
        configs.push(match loaded {
            AboveScope::Loaded(config) => config.map(|boxed| *boxed),
            AboveScope::TooDeep(refusal) => {
                if i == 0 {
                    too_deep = Some(refusal);
                }
                None
            }
        });
    }
    Ok(Above::Searched {
        configs,
        ended_by_legacy: found.ended_by_legacy,
        too_deep,
    })
}

/// Whether `nearest`, the nearest config of `doc`, excludes it, as `slopvac lint` decides
/// under the migrated configs (`docs/contract/config.md`, sections 2 and 4). The nearest
/// config is the one [`Sink::nearest`] finds, or else the one that lint finds above the root.
/// `base` is the canonical form of `root`, the form the loader gives each config's directory.
fn is_excluded(root: &Path, base: &Path, nearest: Option<&LoadedConfig>, doc: &Path) -> bool {
    let path = base.join(doc.strip_prefix(root).unwrap_or(doc));
    nearest.is_some_and(|config| {
        path.strip_prefix(&config.root)
            .is_ok_and(|rel| config.is_excluded(rel))
    })
}

fn rel(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root).unwrap_or(path).to_owned()
}

/// Refuse a directory with more than one config source: `slopvac.toml`, `.slopvac.toml` and
/// a `[tool.slopvac]` table, which `pyproject` says it holds.
fn one_source(root: &Path, found: &Dir, pyproject: bool) -> Result<(), Error> {
    let sources = usize::from(found.main) + usize::from(found.dot) + usize::from(pyproject);
    if sources > 1 {
        return Err(Error::Conflict(
            MigrateText::ConfigSources {
                directory: rel(root, &found.path).display().to_string(),
            }
            .to_string(),
        ));
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "one planning step; the arguments are its inputs"
)]
fn plan_dir(
    root: &Path,
    found: &Dir,
    renames: &RenameTable,
    options: Options,
    bounds: &Bounds,
    budget: &mut Budget,
    plan: &mut Sink,
    dropped: &mut Blockers,
) -> Result<(), Error> {
    let dir = &found.path;
    let main_cfg = dir.join("slopvac.toml");
    let dot = dir.join(".slopvac.toml");
    let pyproject = dir.join("pyproject.toml");
    let py_text = if found.pyproject {
        Some(budget.read(&pyproject, Kind::Config)?)
    } else {
        None
    };
    let py_table = match py_text.as_deref() {
        Some(text) => extract_tool_table(text, &rel(root, &pyproject))?,
        None => None,
    };
    one_source(root, found, py_table.is_some())?;
    let (source, origin, old) = if found.main {
        (
            main_cfg.clone(),
            Origin::InPlace,
            budget.read(&main_cfg, Kind::Config)?,
        )
    } else if found.dot {
        (
            dot.clone(),
            Origin::Dotfile,
            budget.read(&dot, Kind::Config)?,
        )
    } else if let (Some((extracted, _)), true) = (&py_table, py_text.is_some()) {
        (pyproject.clone(), Origin::Pyproject, extracted.clone())
    } else {
        return Ok(());
    };
    let file = rel(root, &source);
    let label = file.display().to_string();
    let py = py_text.as_deref().filter(|_| origin == Origin::Pyproject);
    let outer = py.and_then(|t| key_lines(t).ok());
    let migrate = |options| migrate_config_in(&old, &file, renames, options, outer.as_ref());
    let rewrite = match migrate(options) {
        Ok(rw) => rw,
        Err(e) => {
            // A migrated config passed the nesting check before the rewrite found it
            // migrated. When the rewrite fails, the run fails, and the documents under this
            // config are still read for their blockers, so the user sees all in one pass.
            let scope = if matches!(e, Error::AlreadyMigrated { .. }) {
                load_scope(&main_cfg, &label, &old, bounds, budget)?
            } else {
                None
            };
            plan.scopes.insert(dir.clone(), scope);
            return match pyproject_lines(e, py) {
                Error::AlreadyMigrated { .. } => Ok(()),
                Error::Dropped(d) => {
                    dropped.extend(d);
                    Ok(())
                }
                e => Err(e),
            };
        }
    };
    let target = rel(root, &main_cfg);
    let loaded = check_loads(&main_cfg, &target.display().to_string(), &rewrite.text)?;
    plan.scopes.insert(dir.clone(), Some(loaded));
    plan.record_before(target, &label, options, &rewrite.text, migrate);
    plan.note_lowered_superficial_ing(&label, &old, options);
    for n in rewrite.notes {
        plan.notes.push(format!("{label}: {n}"));
    }
    for d in rewrite.removed_categories {
        plan.notes
            .push(format!("{label}: {}", d.category_removed_notice()));
    }
    for d in rewrite.removed_rules {
        plan.notes
            .push(format!("{label}: {}", d.rule_removed_notice()));
    }
    let references = blocklist::references(&old);
    let lines = key_lines(&old).unwrap_or_default();
    let moved = Moved {
        root,
        label: &label,
        origin,
        old,
        new: rewrite.text,
        dot: &dot,
        pyproject: &pyproject,
        py_text,
        py_table,
    };
    moved.record(&main_cfg, plan);
    plan_blocklists(
        root,
        dir,
        &Referrer {
            file: &file,
            references: &references,
            lines: &lines,
            outer: outer.as_ref(),
        },
        budget,
        plan,
        dropped,
    )?;
    Ok(())
}

impl Sink {
    /// Refuse the plan when the nearest config of `doc` is a `slopvac.toml` symlink. The walk
    /// leaves it out of `scopes`, but lint follows it and takes it as the nearest config, so
    /// falling back to a parent config would select documents that lint does not.
    ///
    /// # Errors
    /// [`crate::messages::config_symlink`], naming the link.
    fn refuse_linked_config(&self, root: &Path, doc: &Path) -> Result<(), Error> {
        for dir in enclosing_dirs(doc, root, self.ceiling.as_deref()) {
            let config = dir.join("slopvac.toml");
            if std::fs::symlink_metadata(&config).is_ok_and(|m| m.file_type().is_symlink())
                && config.is_file()
            {
                return Err(crate::messages::config_symlink(
                    &slopvac_fs::display_under_root(&config, root),
                ));
            }
            if self.scopes.contains_key(dir) {
                break;
            }
        }
        Ok(())
    }

    /// The 3.0 config of the nearest directory of `doc` at or below `root` that holds a
    /// config, or `None` when no directory there holds one. The walk never enters a nested
    /// repository, so no repository root lies between.
    /// Whether a config at or below the root that encloses the nearest config of `doc`
    /// excludes it, as lint decides (`docs/contract/config.md`, section 2, rule 8): the
    /// `exclude` of every config on the way up reaches `doc`, and a config there that could
    /// not be built or loaded adds none. The walk ends where [`Sink::nearest`]'s does; the plan
    /// enters no nested repository, so no ceiling lies between.
    fn enclosing_excludes(&self, root: &Path, base: &Path, doc: &Path) -> bool {
        enclosing_dirs(doc, &self.root, self.ceiling.as_deref())
            .filter_map(|dir| self.scopes.get(dir))
            .any(|config| is_excluded(root, base, config.as_ref(), doc))
    }

    /// Whether the config that governs the held built-in directory `held` re-includes it, so
    /// the walk of `lint` opens it: the nearest config at or below the root, else the nearest
    /// one above it. A config that could not be built or loaded lets the walk enter every
    /// directory, and so does a 2.x config source above the root where lint's discovery
    /// fails; no config at all keeps the built-in list.
    ///
    /// # Errors
    /// A `slopvac.toml` symlink that governs `held`, as [`Sink::refuse_linked_config`]
    /// refuses it, and those of [`scope_above`].
    fn reincludes(
        &self,
        bounds: &Bounds,
        home: Option<&Path>,
        above: &mut Above,
        budget: &mut Budget,
        root: &Path,
        held: &Path,
    ) -> Result<bool, Error> {
        // Lint follows a linked config and decides from it; the walk does not read it.
        self.refuse_linked_config(root, held)?;
        if self.nearest(held).is_none() && !self.capped(held) && matches!(above, Above::Unsearched)
        {
            *above = scope_above(bounds, home, budget)?;
        }
        let governing = match (self.nearest(held), &*above) {
            (Some(Some(config)), _) => config,
            (Some(None), _) => return Ok(true),
            (None, _) if self.capped(held) => return Ok(false),
            (
                None,
                Above::Searched {
                    configs,
                    ended_by_legacy,
                    ..
                },
            ) => match configs.first() {
                Some(Some(config)) => config,
                Some(None) => return Ok(true),
                None => return Ok(*ended_by_legacy),
            },
            (None, Above::Unsearched) => return Ok(false),
        };
        let canonical = bounds.base.join(held.strip_prefix(root).unwrap_or(held));
        Ok(slopvac_config::reincludes_dir(governing, &canonical))
    }

    fn nearest(&self, doc: &Path) -> Option<&Option<LoadedConfig>> {
        enclosing_dirs(doc, &self.root, self.ceiling.as_deref())
            .find_map(|dir| self.scopes.get(dir))
    }

    /// Whether the lookup for `doc` ends at the home directory with no config found, so no
    /// config above the root applies.
    fn capped(&self, doc: &Path) -> bool {
        capped_by_home(doc, &self.root, self.ceiling.as_deref())
    }

    /// Note the level that 3.x lowers under the 2.x config `label`, whose text is `old`.
    fn note_lowered_superficial_ing(&mut self, label: &str, old: &str, options: Options) {
        if crate::preserve_doc::lowers_superficial_ing(old, options.preserve_behavior) {
            let file = label.to_owned();
            self.notes
                .push(MigrateText::NoteSuperficialIngLowered { file }.to_string());
        }
    }

    /// Record what the 2.x config `label` meant, in 3.0 terms, for the before side of the
    /// lint at `path`: the `--preserve-behavior` rewrite from `migrate`, which reproduces
    /// the 2.x thresholds and rule levels but for the level docs/contract/profiles.md,
    /// section 1, changes. When that rewrite cannot run on the config, such as on an override
    /// glob outside its grammar, the before side takes `written`, the rewrite the plan writes, and
    /// the plan warns that the baseline of this config is approximate.
    fn record_before(
        &mut self,
        path: PathBuf,
        label: &str,
        options: Options,
        written: &str,
        migrate: impl Fn(Options) -> Result<crate::Rewrite, Error>,
    ) {
        let meant = if options.preserve_behavior {
            written.to_owned()
        } else {
            match migrate(Options {
                preserve_behavior: true,
            }) {
                Ok(rw) => rw.text,
                Err(e) => {
                    let (line, reason) = located(&e);
                    self.warnings.push(
                        MigrateText::NoteBeforeApproximate {
                            file: label.to_owned(),
                            line: line.to_string(),
                            reason,
                        }
                        .to_string(),
                    );
                    self.approximate.push(label.to_owned());
                    written.to_owned()
                }
            }
        };
        self.before.push((path, meant));
    }
}

/// The line and the reason of a failed `--preserve-behavior` rewrite.
fn located(e: &Error) -> (usize, String) {
    match e {
        Error::OverrideOverlap { line, reason, .. }
        | Error::BlocklistLayout { line, reason, .. } => (*line, reason.clone()),
        Error::CategoryUnderSwitch {
            line,
            block,
            switch,
            ..
        } => (
            *line,
            messages::category_under_switch_reason(*line, *block, *switch),
        ),
        Error::OverrideShape { line, at, .. } => {
            (*line, messages::override_shape_reason(*line, at))
        }
        Error::Dropped(records) => records
            .first()
            .map_or_else(|| (1, e.to_string()), |r| (r.line, r.reason.clone())),
        other => (1, other.to_string()),
    }
}

/// The blocklist settings of one config, with where to find their lines.
struct Referrer<'a> {
    file: &'a Path,
    references: &'a [blocklist::Reference],
    lines: &'a KeyLines,
    outer: Option<&'a KeyLines>,
}

/// Plan the rewrite of each blocklist the config names.
fn plan_blocklists(
    root: &Path,
    dir: &Path,
    from: &Referrer<'_>,
    budget: &mut Budget,
    plan: &mut Sink,
    dropped: &mut Blockers,
) -> Result<(), Error> {
    for reference in from.references {
        let line = from
            .outer
            .and_then(|o| o.line(&KeyPath::parse(&reference.key).below(&["tool", "slopvac"])))
            .or_else(|| from.lines.line(&KeyPath::parse(&reference.key)))
            .unwrap_or(1);
        let planned = blocklist::plan_reference(
            root,
            dir,
            reference,
            from.file,
            line,
            &mut plan.blocklists,
            budget,
        )?;
        match planned {
            Planned::Skip => {}
            Planned::Rewrite {
                path,
                old,
                new,
                notes,
            } => {
                for note in notes {
                    plan.notes.push(note);
                }
                // The before side reads the blocklist in its 3.0 form too: the 2.x file has no
                // `schema_version`, which 3.0 refuses to load.
                plan.before.push((path.clone(), new.clone()));
                plan.changes.push(Change {
                    path,
                    kind: ChangeKind::Write,
                    old: Some(old),
                    new: Some(new),
                });
            }
            Planned::Blocked(records) => dropped.extend(records),
        }
    }
    Ok(())
}

/// The 2.x config text and the 3.0 text that replaces it.
struct Moved<'a> {
    root: &'a Path,
    label: &'a str,
    origin: Origin,
    old: String,
    new: String,
    dot: &'a Path,
    pyproject: &'a Path,
    py_text: Option<String>,
    py_table: Option<(String, String)>,
}

impl Moved<'_> {
    /// Adds the changes and notes for the move to `plan`.
    fn record(self, main_cfg: &Path, plan: &mut Sink) {
        let Self {
            root,
            label,
            origin,
            old,
            new,
            dot,
            pyproject,
            py_text,
            py_table,
        } = self;
        let rewrite_text = new;
        let target = rel(root, main_cfg);
        match origin {
            Origin::InPlace => plan.changes.push(Change {
                path: target,
                kind: ChangeKind::Write,
                old: Some(old),
                new: Some(rewrite_text),
            }),
            Origin::Dotfile => {
                plan.notes.push(
                    MigrateText::NoteRenamedDotfile {
                        label: label.to_string(),
                    }
                    .to_string(),
                );
                plan.changes.push(Change {
                    path: target,
                    kind: ChangeKind::Write,
                    old: None,
                    new: Some(rewrite_text),
                });
                plan.changes.push(Change {
                    path: rel(root, dot),
                    kind: ChangeKind::Delete,
                    old: Some(old),
                    new: None,
                });
            }
            Origin::Pyproject => {
                plan.notes.push(
                    MigrateText::NoteMovedPyproject {
                        label: label.to_string(),
                    }
                    .to_string(),
                );
                plan.changes.push(Change {
                    path: target,
                    kind: ChangeKind::Write,
                    old: None,
                    new: Some(rewrite_text),
                });
                plan.changes.push(Change {
                    path: rel(root, pyproject),
                    kind: ChangeKind::Write,
                    old: py_text,
                    new: py_table.map(|(_, stripped)| stripped),
                });
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    InPlace,
    Dotfile,
    Pyproject,
}

/// Point the lines of a config error at `pyproject.toml` when the config came from
/// its `[tool.slopvac]` table. `py` is the `pyproject.toml` text in that case.
fn pyproject_lines(e: Error, py: Option<&str>) -> Error {
    match e {
        Error::OverrideOverlap {
            file,
            line,
            block,
            reason,
        } => {
            let line_of = py
                .and_then(|t| key_lines(t).ok())
                .and_then(|l| l.line(&KeyPath::parse(&format!("tool.slopvac.overrides[{block}]"))));
            Error::OverrideOverlap {
                line: line_of.unwrap_or(line),
                file,
                block,
                reason,
            }
        }
        Error::InvalidType {
            file,
            line,
            message,
        } => {
            let line_of = py
                .and_then(|t| key_lines(t).ok())
                .and_then(|l| l.line(&KeyPath::parse("tool.slopvac.schema_version")));
            Error::InvalidType {
                line: line_of.unwrap_or(line),
                file,
                message,
            }
        }
        e => e,
    }
}

/// The `[tool.slopvac]` table as a standalone document, and `pyproject.toml` text
/// without it. Unrelated content and comments in `pyproject.toml` stay as they are.
/// `None` when the file has no `[tool.slopvac]` table.
///
/// # Errors
/// [`Error::Parse`] naming `file` and the line, when the text is not valid TOML.
fn extract_tool_table(text: &str, file: &Path) -> Result<Option<(String, String)>, Error> {
    let shown = file.display().to_string();
    crate::nesting::check(text).map_err(|refusal| match refusal {
        Refusal::TooDeep(e) => Error::Dropped(vec![e.dropped(file, crate::nesting::TABLES_KEY)]),
        Refusal::ParserFailed => Error::Parse {
            file: shown.clone(),
            message: MigratePhrase::ParserFailed.as_static().to_owned(),
        },
        Refusal::Invalid(e) => Error::toml(&shown, text, &e),
    })?;
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| Error::toml(&shown, text, &e))?;
    Ok(split_tool_table(&mut doc))
}

/// Drop the blank lines before the first comment of the table's header. They separated it from
/// the `pyproject.toml` content above, and the standalone file would start with them.
fn drop_leading_blank_lines(t: &mut Table) {
    let Some(prefix) = t.decor().prefix().and_then(RawString::as_str) else {
        return;
    };
    // Drop whole whitespace-only lines; the indentation of the comment line stays.
    let mut rest = prefix;
    while let Some((line, tail)) = rest.split_once('\n') {
        if !line.trim().is_empty() {
            break;
        }
        rest = tail;
    }
    let trimmed = rest.to_owned();
    t.decor_mut().set_prefix(trimmed);
}

fn split_tool_table(doc: &mut DocumentMut) -> Option<(String, String)> {
    let table = match doc.get("tool")?.get("slopvac")? {
        Item::Table(t) => {
            let mut t = t.clone();
            t.set_dotted(false);
            drop_leading_blank_lines(&mut t);
            t
        }
        Item::Value(Value::InlineTable(t)) => t.clone().into_table(),
        _ => return None,
    };
    let tool = doc.get_mut("tool")?.as_table_like_mut()?;
    tool.remove("slopvac");
    if tool.is_empty() {
        doc.remove("tool");
    }
    let mut standalone = DocumentMut::new();
    *standalone.as_table_mut() = table;
    Some((standalone.to_string(), doc.to_string()))
}

/// Plan the directive and steering rewrite of one document. A directive id with no
/// rename entry stops the migration (docs/contract/config.md, section 5.2), so it
/// goes to `dropped` with the other blocking settings.
#[expect(
    clippy::too_many_arguments,
    reason = "one planning step; the arguments are its inputs"
)]
fn plan_document(
    root: &Path,
    path: &Path,
    kind: &FileKind,
    renames: &RenameTable,
    steering: &str,
    budget: &mut Budget,
    plan: &mut Sink,
    dropped: &mut Blockers,
) -> Result<(), Error> {
    let old = budget.read(path, Kind::Document)?;
    let label = rel(root, path);
    if *kind == FileKind::Mdx {
        warn_mdx_directives(&label, &old, renames, &mut plan.warnings);
        return Ok(());
    }
    let (mut text, found) = rewrite_directives(&old, renames);
    if text != old {
        plan.before
            .push((label.clone(), before_directives(&old, renames)));
    }
    for r in &found.removed {
        plan.notes.push(
            Dropped::new(
                label.as_path(),
                MigrateText::DirectiveKey { id: r.id.clone() }.to_string(),
                r.line,
                MigratePhrase::ReasonRuleGone.as_static(),
            )
            .rule_removed_notice(),
        );
    }
    for line in &found.invalid {
        plan.warnings.push(
            MigrateText::DirectiveInvalid {
                path: label.display().to_string(),
                line: line.to_string(),
            }
            .to_string(),
        );
    }
    dropped.extend(found.unknown.into_iter().map(|u| {
        Dropped::new(
            label.as_path(),
            MigrateText::DirectiveKey { id: u.id.clone() }.to_string(),
            u.line,
            MigratePhrase::ReasonUnknownDirectiveId.as_static(),
        )
    }));
    match rewrite_steering(&text, steering) {
        Ok(Some(new)) => text = new,
        Ok(None) => {}
        Err(msg) => plan.warnings.push(format!("{}: {msg}", label.display())),
    }
    if text != old {
        plan.changes.push(Change {
            path: label,
            kind: ChangeKind::Write,
            old: Some(old),
            new: Some(text),
        });
    }
    Ok(())
}

/// MDX mixes prose with code (ESM blocks, JSX, expressions), so a text rewrite could change
/// what the page runs. Directives in MDX are left alone. Every 2.x directive the parser
/// finds is reported at the line where it starts, whether a rewrite would have changed it
/// or not.
fn warn_mdx_directives(label: &Path, text: &str, renames: &RenameTable, warnings: &mut Capped) {
    let (_, found) = rewrite_directives(text, renames);
    let mut lines: Vec<usize> = found
        .renamed
        .iter()
        .chain(&found.invalid)
        .copied()
        .chain(found.removed.iter().map(|r| r.line))
        .chain(found.unknown.iter().map(|u| u.line))
        .collect();
    lines.sort_unstable();
    lines.dedup();
    for line in lines {
        warnings.push(
            MigrateText::DirectiveMdx {
                path: label.display().to_string(),
                line: line.to_string(),
            }
            .to_string(),
        );
    }
}

/// A unified diff of every change in the plan.
#[must_use]
pub fn render_diff(plan: &Plan) -> String {
    let mut out = String::new();
    for c in &plan.changes {
        let name = c.path.display();
        let old = c.old.as_deref().unwrap_or("");
        let new = c.new.as_deref().unwrap_or("");
        let a = if c.old.is_some() {
            format!("a/{name}")
        } else {
            "/dev/null".to_owned()
        };
        let b = if c.new.is_some() {
            format!("b/{name}")
        } else {
            "/dev/null".to_owned()
        };
        let diff = TextDiff::from_lines(old, new);
        let _ = write!(out, "{}", diff.unified_diff().header(&a, &b));
    }
    out
}
