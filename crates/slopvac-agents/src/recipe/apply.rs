//! Plan, check, apply and remove for a plugin recipe (hook wiring design, sections 6.2 to 6.5).
//!
//! Every path goes through the policy of section 6.3 before anything is written. A write runs
//! in the documented order: stage the temporary file, record `pending` with both identities,
//! run the guard again, rename, record `done`. A removal records `pending`, runs the path checks
//! and the guard, unlinks, prunes the directories setup created, and deletes the entry. The
//! guard walks the path again from the root without following a link, checks that the parent is
//! the directory the file was staged in, and compares the target's device, inode, length and
//! SHA-256 with the identity that validation recorded.

use std::path::{Path, PathBuf};

use cap_std::fs::Dir;
use slopvac_fs::owned::{self, NodeKind, Target};
use slopvac_plugins::hooks::{RecipeAction, RecipeFile};

use super::hook;
use super::journal::{
    self, Action, DirId, Entry, FileId, Held, Journal, Prior, RootId, StagedId, State,
};
use super::policy::{self, Refusal};
use crate::block::{self, State as BlockState};
use crate::error::AgentsError;
use crate::fsx::Project;
use crate::messages::{AgentsMessage, AgentsText};

/// The mode of a file that a recipe creates.
const NEW_FILE_MODE: u32 = 0o644;

/// Who a recipe's journal entries belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    /// The plugin id.
    pub plugin: String,
    /// The harness the recipe sets up.
    pub harness: String,
    /// The trust hash of the plugin tree that planned the writes.
    pub trust_hash: String,
}

/// The parts of the path policy that the command line and the config supply.
#[derive(Debug, Clone, Default)]
pub struct Policy {
    allow: Vec<String>,
    protected: Vec<(u64, u64)>,
}

impl Policy {
    /// A policy with the exact `--allow-path` values `allow` and the protected files
    /// `protected`: the root config and every file of its `extends` graph, matched by device and
    /// inode. A protected file that cannot be read protects nothing, since no write can reach it.
    #[must_use]
    pub fn new(allow: Vec<String>, protected: &[PathBuf]) -> Self {
        use std::os::unix::fs::MetadataExt as _;
        let protected = protected
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok())
            .map(|m| (m.dev(), m.ino()))
            .collect();
        Self { allow, protected }
    }

    /// Whether a plugin fixer may not edit the file `file`, which sits at `path` under the
    /// project root: the deny table of section 6.3 lists `path` (a `--allow-path` row too, since
    /// a fixer has no flag), or `file` is the root config or a file of its `extends` graph,
    /// matched by device and inode.
    #[must_use]
    pub fn withholds_from_fixers(&self, path: &str, file: &std::path::Path) -> bool {
        use std::os::unix::fs::MetadataExt as _;
        super::policy::is_listed(path)
            || std::fs::metadata(file).is_ok_and(|m| self.protected.contains(&(m.dev(), m.ino())))
    }
}

/// What a recipe command did: the lines to print, the errors to report and the exit code.
#[derive(Debug, Default)]
pub struct Report {
    /// One line per plan entry.
    pub lines: Vec<String>,
    /// One row per plan entry, for the machine report.
    pub rows: Vec<Row>,
    /// Every refusal and failure, in the order they happened.
    pub errors: Vec<AgentsError>,
    /// The exit code: 0, 1 for drift under `--check`, or 2.
    pub exit: u8,
}

/// One plan entry as `setup --format json` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// `write`, `merge` or `remove`.
    pub action: &'static str,
    /// The path as the plan names it, unescaped.
    pub path: String,
    /// The byte count of the planned content, none for a `remove`.
    pub bytes: Option<usize>,
    /// Whether the path is on an `--allow-path` row of the deny list.
    pub needs_allow_path: bool,
    /// `planned`, `current`, `missing`, `stale`, `malformed`, `committed`, `unchanged`,
    /// `failed`, `not-attempted` or `removed`.
    pub state: &'static str,
    /// The planned content, kept for `--diff`.
    pub content: Option<String>,
}

impl Row {
    fn of(file: &RecipeFile, state: &'static str) -> Self {
        Self {
            action: action_word(file.action),
            path: file.path.clone(),
            bytes: file.content.as_ref().map(String::len),
            needs_allow_path: policy::needs_allow(&file.path),
            state,
            content: file.content.clone(),
        }
    }

    /// The line of the text report: action or state, path, byte count and the allow mark.
    fn line(&self, word: &str) -> String {
        let (action, path) = (word.to_owned(), slopvac_sanitize::line(&self.path));
        match (self.bytes, self.needs_allow_path) {
            (None, _) => AgentsText::RecipePlanLine { action, path }.to_string(),
            (Some(bytes), false) => AgentsText::RecipePlanEntry {
                action,
                path,
                bytes,
            }
            .to_string(),
            (Some(bytes), true) => AgentsText::RecipePlanEntryAllow {
                action,
                path,
                bytes,
            }
            .to_string(),
        }
    }
}

impl Report {
    /// Record one outcome as a row and as its text line, so both reports show the same paths.
    fn push(&mut self, row: Row, word: &str) {
        self.lines.push(row.line(word));
        self.rows.push(row);
    }

    /// The finished report: its exit code, and with `withhold` every error replaced by
    /// [`AgentsError::withheld`].
    fn finish(mut self, drift: bool, withhold: bool) -> Self {
        self.exit = if self.errors.is_empty() {
            u8::from(drift)
        } else {
            2
        };
        if withhold {
            self.errors = self.errors.into_iter().map(AgentsError::withheld).collect();
        }
        self
    }
}

/// A plugin recipe bound to one checkout.
pub struct Recipe {
    project: Project,
    root: PathBuf,
    state_dir: PathBuf,
    owner: Owner,
    policy: Policy,
    /// Whether the plugin that planned the paths receives environment variables, so that no
    /// error shows a path it chose (config.md, section 1.3.1).
    withhold: bool,
}

/// Where a plan path sits: the deepest directory of its path that exists, opened without
/// following a link, the components below it that do not exist, and the file name.
struct Place {
    anchor: Dir,
    missing: Vec<String>,
    name: String,
}

/// The target of a path, as validation or the guard read it.
#[derive(Debug, Clone)]
enum Current {
    Absent,
    File {
        id: FileId,
        mode: u32,
        bytes: Vec<u8>,
    },
}

impl Current {
    fn id(&self) -> Option<&FileId> {
        match self {
            Self::Absent => None,
            Self::File { id, .. } => Some(id),
        }
    }
}

/// One validated plan entry.
enum Op {
    /// Nothing to do: the target already holds what the plan wants.
    Skip,
    /// A write of `kind` with `content` over the target as validation read it. The commit
    /// refuses a target whose identity is no longer `current`'s.
    Write {
        kind: Kind,
        content: String,
        current: Current,
    },
    /// Remove an owned file or block.
    Remove,
}

/// The refusal of `path` for `why`. A deny-list row and an `--allow-path` row without the flag
/// have codes of their own, `recipe-path-denied` and `recipe-path-needs-allow`; every other rule
/// is `recipe-path-refused` with the reason.
pub(super) fn refused(path: &str, why: Refusal) -> AgentsError {
    let path = slopvac_sanitize::line(path);
    let reason = why.reason().to_owned();
    AgentsError::coded(&match why {
        Refusal::Denied => AgentsMessage::RecipePathDenied { path, reason },
        Refusal::NeedsAllow => AgentsMessage::RecipePathNeedsAllow { path, reason },
        _ => AgentsMessage::RecipePathRefused { path, reason },
    })
}

/// Refuse a write whose completed journal holds a value granted to a plugin of this process:
/// `journal` with the entry at `at` removed for an unmerge, else `done` with no prior. A write
/// checks it before the target changes, so a value that only that journal would hold is refused
/// then, not at the last save after the rename (config.md, section 1.3.1).
fn completes_ungranted(journal: &Journal, at: usize, kind: Kind) -> Result<(), AgentsError> {
    let mut done = journal.clone();
    if kind == Kind::Unmerge {
        done.entries.remove(at);
    } else {
        done.entries[at].state = State::Done;
        done.entries[at].prior = None;
    }
    if done.discloses_granted() {
        return Err(refused(".", Refusal::Granted));
    }
    Ok(())
}

fn coded(message: impl FnOnce(String) -> AgentsMessage, path: &str) -> AgentsError {
    AgentsError::coded(&message(slopvac_sanitize::line(path)))
}

fn io(path: &str, e: std::io::Error) -> AgentsError {
    AgentsError::io(slopvac_sanitize::line(path), e)
}

impl Recipe {
    /// A recipe of `owner` over the checkout at `root`, journalled under `state_dir`.
    ///
    /// # Errors
    /// The root cannot be opened.
    pub fn new(
        root: &Path,
        state_dir: &Path,
        owner: Owner,
        policy: Policy,
    ) -> Result<Self, AgentsError> {
        Ok(Self {
            project: Project::open(root)?,
            root: root.to_path_buf(),
            state_dir: state_dir.to_path_buf(),
            owner,
            policy,
            withhold: false,
        })
    }

    /// This recipe with the errors of every command withheld when `withhold`: each keeps its
    /// code, and its text, paths and cause are replaced by one sentence. A caller passes
    /// `Plugin::withholds_text` of the plugin that planned the paths, because a plugin that
    /// receives environment variables can quote a value in a path, and a path that setup refuses
    /// or fails on is no result the user asked for. The plan lines and rows stay as they are:
    /// they show what setup writes.
    #[must_use]
    pub const fn withholding(mut self, withhold: bool) -> Self {
        self.withhold = withhold;
        self
    }

    /// `report`, finished: every report of a command leaves through here, so a withheld recipe
    /// returns no error with its text.
    fn finish(&self, report: Report, drift: bool) -> Report {
        report.finish(drift, self.withhold)
    }

    fn point(&self, at: &str, path: &str) {
        hook::point(&self.root, at, path);
    }

    fn root_id(&self) -> Result<RootId, AgentsError> {
        let node = owned::dir_node(self.project.dir()).map_err(|e| io(".", e))?;
        let path = std::fs::canonicalize(&self.root).map_err(|e| io(".", e))?;
        Ok(RootId {
            device: node.device,
            inode: node.inode,
            path: path.to_string_lossy().into_owned(),
        })
    }

    /// Rule 2: walk `path` from the root, opening each directory without following a link.
    fn walk(&self, path: &str) -> Result<Place, AgentsError> {
        let parts = policy::components(path).map_err(|w| refused(path, w))?;
        let Some((name, dirs)) = parts.split_last() else {
            return Err(refused(path, Refusal::Outside));
        };
        let mut anchor = self.project.dir().try_clone().map_err(|e| io(path, e))?;
        let mut missing = Vec::new();
        for part in dirs {
            if !missing.is_empty() {
                missing.push((*part).to_owned());
                continue;
            }
            match owned::node_at(&anchor, part.as_ref()).map_err(|e| io(path, e))? {
                None => missing.push((*part).to_owned()),
                Some(node) if node.kind == NodeKind::Dir => {
                    anchor = owned::open_dir_nofollow(&anchor, part.as_ref()).map_err(|e| {
                        if slopvac_fs::is_symlink_loop(&e) {
                            refused(path, Refusal::Link)
                        } else {
                            io(path, e)
                        }
                    })?;
                }
                Some(node) if node.kind == NodeKind::Symlink => {
                    return Err(refused(path, Refusal::Link));
                }
                Some(_) => return Err(refused(path, Refusal::NotRegular)),
            }
        }
        Ok(Place {
            anchor,
            missing,
            name: (*name).to_owned(),
        })
    }

    /// Rules 2, 4 and 7 on the target of `place`: no link, a regular file with one link, and
    /// not a protected file.
    fn inspect(&self, path: &str, place: &Place) -> Result<Current, AgentsError> {
        if !place.missing.is_empty() {
            return Ok(Current::Absent);
        }
        match owned::read_target(&place.anchor, place.name.as_ref()).map_err(|e| io(path, e))? {
            Target::Absent => Ok(Current::Absent),
            Target::Other(node) if node.kind == NodeKind::Symlink => {
                Err(refused(path, Refusal::Link))
            }
            Target::Other(_) => Err(refused(path, Refusal::NotRegular)),
            Target::File { node, bytes } => {
                if self.policy.protected.contains(&node.id()) {
                    return Err(refused(path, Refusal::Protected));
                }
                if node.links > 1 {
                    return Err(refused(path, Refusal::HardLinked));
                }
                Ok(Current::File {
                    id: FileId::of(&node, &bytes),
                    mode: node.mode,
                    bytes,
                })
            }
        }
    }

    /// Rules 2 to 7 for one path, without the duplicate check, after the granted-value check: a
    /// path that holds the exact value of a variable granted to a plugin of this process is
    /// refused before any rule reads the tree, so no plan line, row, `--diff` header, journal
    /// entry or file carries it (config.md, section 1.3.1). Only exact values of 8 bytes or
    /// more are found ([`slopvac_plugins::granted`]).
    fn check_path(&self, path: &str) -> Result<(Place, Current), AgentsError> {
        if slopvac_plugins::granted::name_in(path).is_some() {
            return Err(refused(path, Refusal::Granted));
        }
        policy::lexical(path, &self.policy.allow).map_err(|w| refused(path, w))?;
        let place = self.walk(path)?;
        let current = self.inspect(path, &place)?;
        Ok((place, current))
    }

    /// Every rule of section 6.3 over the whole plan, rule 5 included. The first refusal stops.
    fn check_plan(&self, files: &[RecipeFile]) -> Result<Vec<Current>, AgentsError> {
        let mut names = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        let mut out = Vec::new();
        for file in files {
            let (_, current) = self.check_path(&file.path)?;
            let fresh_name = policy::same_name_keys(&file.path)
                .into_iter()
                .all(|k| names.insert(k));
            let fresh_id = current
                .id()
                .is_none_or(|id| ids.insert((id.device, id.inode)));
            if !(fresh_name && fresh_id) {
                return Err(refused(&file.path, Refusal::Duplicate));
            }
            if file.action == RecipeAction::Merge
                && !file.content.as_deref().is_some_and(block::holds_one_block)
            {
                return Err(AgentsError::coded(&AgentsMessage::RecipePathRefused {
                    path: slopvac_sanitize::line(&file.path),
                    reason: crate::messages::AgentsPhrase::RecipeWhyNoBlock
                        .as_static()
                        .to_owned(),
                }));
            }
            out.push(current);
        }
        Ok(out)
    }

    /// Show the plan: one line per entry, after the path policy.
    #[must_use]
    pub fn show(&self, files: &[RecipeFile]) -> Report {
        let mut report = Report::default();
        match self.check_plan(files) {
            Ok(_) => {
                for file in files {
                    let row = Row::of(file, "planned");
                    report.lines.push(row.line(row.action));
                    report.rows.push(row);
                }
            }
            Err(e) => report.errors.push(e),
        }
        self.finish(report, false)
    }

    /// `--check`: compare the plan with the tree, writing nothing. A `write` target must hold
    /// the content, a `merge` target the block, and a `remove` target must be absent.
    #[must_use]
    pub fn check(&self, files: &[RecipeFile]) -> Report {
        let mut report = Report::default();
        let currents = match self.check_plan(files) {
            Ok(c) => c,
            Err(e) => {
                report.errors.push(e);
                return self.finish(report, false);
            }
        };
        let mut drift = false;
        for (file, current) in files.iter().zip(currents) {
            let content = file.content.as_deref().unwrap_or_default();
            let state = match (file.action, &current) {
                (RecipeAction::Write, Current::File { bytes, .. })
                    if bytes == content.as_bytes() =>
                {
                    BlockState::Current
                }
                (RecipeAction::Write | RecipeAction::Merge, Current::Absent) => BlockState::Missing,
                (RecipeAction::Write | RecipeAction::Remove, Current::File { .. }) => {
                    BlockState::Stale
                }
                (RecipeAction::Merge, Current::File { bytes, .. }) => std::str::from_utf8(bytes)
                    .map_or(BlockState::Malformed, |text| {
                        block::text_state(text, content)
                    }),
                (RecipeAction::Remove, Current::Absent) => BlockState::Current,
            };
            drift |= state != BlockState::Current;
            let row = Row::of(file, state_id(state));
            report.lines.push(row.line(state.word()));
            report.rows.push(row);
        }
        self.finish(report, drift)
    }

    /// `--apply`: resolve pending entries, validate the whole plan, then commit it in order.
    #[must_use]
    pub fn apply(&self, files: &[RecipeFile]) -> Report {
        let mut report = Report::default();
        let (held, mut journal) = match self.open() {
            Ok(open) => open,
            Err(e) => {
                report.errors.push(e);
                return self.finish(report, false);
            }
        };
        if let Err(e) = self.recover(&held, &mut journal, &mut report) {
            report.errors.push(e);
            return self.finish(report, false);
        }
        let ops = match self.validate(files, &journal) {
            Ok(ops) => ops,
            Err(e) => {
                report.errors.push(e);
                return self.finish(report, false);
            }
        };
        let total = ops.iter().filter(|op| !matches!(op, Op::Skip)).count();
        let mut committed = 0;
        for (at, (file, op)) in files.iter().zip(ops).enumerate() {
            let done = match op {
                Op::Skip => {
                    report.push(Row::of(file, "unchanged"), "unchanged");
                    continue;
                }
                Op::Write {
                    kind,
                    content,
                    current,
                } => self.write(&held, &mut journal, &file.path, &content, kind, &current),
                Op::Remove => self.remove_entry(&held, &mut journal, &file.path),
            };
            if let Err(e) = done {
                report.errors.push(e);
                report.push(Row::of(file, "failed"), "failed");
                for rest in files.iter().skip(at + 1) {
                    report.push(Row::of(rest, "not-attempted"), "not-attempted");
                }
                report
                    .errors
                    .push(AgentsError::coded(&AgentsMessage::RecipeApplyPartial {
                        committed,
                        total,
                    }));
                return self.finish(report, false);
            }
            committed += 1;
            let row = Row::of(file, "committed");
            let word = row.action;
            report.push(row, word);
        }
        self.finish(report, false)
    }

    /// `--remove`: resolve pending entries, then remove every file and block that a `done`
    /// entry of the owner owns. Nothing is spawned. An `abandoned` entry is reported once and
    /// dropped; its file stays.
    #[must_use]
    pub fn remove(&self) -> Report {
        let mut report = Report::default();
        let (held, mut journal) = match self.open() {
            Ok(open) => open,
            Err(e) => {
                report.errors.push(e);
                return self.finish(report, false);
            }
        };
        // An entry that this run's recovery abandons stays as evidence until the next removal.
        let abandoned_before: Vec<String> = journal
            .entries
            .iter()
            .filter(|e| e.state == State::Abandoned)
            .map(|e| e.path.clone())
            .collect();
        if let Err(e) = self.recover(&held, &mut journal, &mut report) {
            report.errors.push(e);
            return self.finish(report, false);
        }
        let paths: Vec<(String, State)> = journal
            .entries
            .iter()
            .filter(|e| e.of(&self.owner.plugin, &self.owner.harness))
            .map(|e| (e.path.clone(), e.state))
            .collect();
        for (path, state) in paths {
            let outcome = match state {
                State::Abandoned if !abandoned_before.contains(&path) => continue,
                State::Abandoned => {
                    if let Some(i) = journal.find(&path) {
                        journal.entries.remove(i);
                    }
                    held.save(&journal).and(Err(coded(
                        |path| AgentsMessage::RecipeRemoveChanged { path },
                        &path,
                    )))
                }
                State::Done => self.remove_entry(&held, &mut journal, &path),
                State::Pending => continue,
            };
            match outcome {
                Ok(()) => {
                    report
                        .lines
                        .push(line(action_word(RecipeAction::Remove), &path));
                    report.rows.push(Row {
                        action: action_word(RecipeAction::Remove),
                        needs_allow_path: policy::needs_allow(&path),
                        path,
                        bytes: None,
                        state: "removed",
                        content: None,
                    });
                }
                Err(e) => report.errors.push(e),
            }
        }
        self.finish(report, false)
    }

    /// Open the journal, refused before any change when it could carry a value granted to a
    /// plugin of this process (config.md, section 1.3.1): the project root path or the owner
    /// that every entry records, or a journal read that already holds one. The journal keeps
    /// the root path as the identity that recovery and removal compare, so a value in it is
    /// refused, not replaced.
    fn open(&self) -> Result<(Held, Journal), AgentsError> {
        let root = self.root_id()?;
        let owner = [
            &root.path,
            &self.owner.plugin,
            &self.owner.harness,
            &self.owner.trust_hash,
        ];
        if owner
            .iter()
            .any(|text| slopvac_plugins::granted::name_in(text).is_some())
        {
            return Err(refused(".", Refusal::Granted));
        }
        let (held, journal) = journal::open(&self.state_dir, &root)?;
        if journal.discloses_granted() {
            return Err(refused(".", Refusal::Granted));
        }
        Ok((held, journal))
    }

    /// Validate the whole plan against the tree and the journal, before any write.
    fn validate(&self, files: &[RecipeFile], journal: &Journal) -> Result<Vec<Op>, AgentsError> {
        let currents = self.check_plan(files)?;
        let mut ops = Vec::new();
        for (file, current) in files.iter().zip(currents) {
            let entry = journal
                .find(&file.path)
                .map(|i| &journal.entries[i])
                .filter(|e| e.of(&self.owner.plugin, &self.owner.harness));
            let owns = |id: &FileId| entry.and_then(Entry::owned) == Some(id);
            let content = file.content.clone().unwrap_or_default();
            let op = match (file.action, &current) {
                (RecipeAction::Write, Current::Absent) => Op::Write {
                    kind: Kind::Create,
                    content,
                    current,
                },
                (RecipeAction::Write, Current::File { id, bytes, .. }) if owns(id) => {
                    if *bytes == content.as_bytes() {
                        Op::Skip
                    } else {
                        Op::Write {
                            kind: Kind::Replace,
                            content,
                            current,
                        }
                    }
                }
                (RecipeAction::Write, Current::File { .. }) => {
                    return Err(coded(
                        |path| AgentsMessage::RecipeTargetExists { path },
                        &file.path,
                    ));
                }
                (RecipeAction::Merge, Current::Absent) => Op::Write {
                    kind: Kind::Merge,
                    content,
                    current,
                },
                (RecipeAction::Merge, Current::File { bytes, .. }) => {
                    let text = std::str::from_utf8(bytes)
                        .map_err(|_| AgentsError::NotUtf8(PathBuf::from(&file.path)))?;
                    if block::text_state(text, &content) == BlockState::Current {
                        Op::Skip
                    } else {
                        block::merged(text, &content, "", Path::new(&file.path))?;
                        Op::Write {
                            kind: Kind::Merge,
                            content,
                            current,
                        }
                    }
                }
                (RecipeAction::Remove, Current::File { id, .. }) if owns(id) => Op::Remove,
                (RecipeAction::Remove, Current::Absent) if entry.is_none() => Op::Skip,
                (RecipeAction::Remove, _) => {
                    return Err(coded(
                        |path| AgentsMessage::RecipeRemoveUnowned { path },
                        &file.path,
                    ));
                }
            };
            ops.push(op);
        }
        Ok(ops)
    }

    /// The guard of a commit or removal: walk `path` again, check that the parent is `parent`,
    /// run rules 2, 4, 6 and 7 again, and compare the target with `before`.
    fn guard(
        &self,
        path: &str,
        parent: &Dir,
        before: Option<&FileId>,
        changed: fn(String) -> AgentsMessage,
    ) -> Result<(), AgentsError> {
        let (place, current) = self.check_path(path)?;
        let same_parent = place.missing.is_empty()
            && owned::dir_node(&place.anchor)
                .map_err(|e| io(path, e))?
                .id()
                == owned::dir_node(parent).map_err(|e| io(path, e))?.id();
        if !same_parent || current.id() != before {
            return Err(coded(changed, path));
        }
        Ok(())
    }

    /// Commit one write in the documented order, over the target as `validated` read it. A
    /// target whose identity is no longer `validated`'s is `recipe-target-changed`, and a
    /// `Create` never replaces an entry, so a file that appears after validation stays as it is.
    fn write(
        &self,
        held: &Held,
        journal: &mut Journal,
        path: &str,
        content: &str,
        kind: Kind,
        validated: &Current,
    ) -> Result<(), AgentsError> {
        let changed = |path| AgentsMessage::RecipeTargetChanged { path };
        let (place, current) = self.check_path(path)?;
        let before = validated.id().cloned();
        if current.id() != before.as_ref() || (kind == Kind::Create && before.is_some()) {
            return Err(coded(changed, path));
        }
        let index = journal.find(path);
        let prior_entry = index
            .map(|i| journal.entries[i].clone())
            .filter(|e| e.state == State::Done && e.of(&self.owner.plugin, &self.owner.harness));
        let mut created_dirs: Vec<DirId> = prior_entry
            .as_ref()
            .map_or_default(|e| e.created_dirs.clone());
        let created_file = match validated {
            Current::Absent => true,
            Current::File { .. } => prior_entry.as_ref().is_some_and(|e| e.created_file),
        };
        let (bytes, mode) = staged_bytes(validated, kind, content, path)?;
        let parent = make_parents(path, place.anchor, &place.missing, &mut created_dirs)?;
        let staged = owned::stage(&parent, place.name.as_ref(), bytes.as_bytes(), mode)
            .map_err(|e| io(path, e))?;
        self.point("staged", path);
        let staged_id = StagedId {
            name: staged.temp_name().to_string_lossy().into_owned(),
            id: FileId::of(staged.node(), bytes.as_bytes()),
        };
        let action = kind.action();
        let pending = Entry {
            plugin: self.owner.plugin.clone(),
            harness: self.owner.harness.clone(),
            trust_hash: self.owner.trust_hash.clone(),
            path: path.to_owned(),
            action,
            state: State::Pending,
            before: before.clone(),
            staged: Some(staged_id),
            created_file,
            created_dirs,
            prior: prior_entry.and_then(|e| {
                e.staged.map(|staged| Prior {
                    action: e.action,
                    staged,
                    created_file: e.created_file,
                })
            }),
        };
        let at = put(journal, pending);
        let undo = |journal: &mut Journal| {
            if !journal.entries[at].restore_prior() {
                journal.entries.remove(at);
            }
            held.save(journal)
        };
        if let Err(e) = held.save(journal) {
            owned::discard(&parent, staged);
            return Err(e);
        }
        self.point("pending", path);
        if let Err(e) = completes_ungranted(journal, at, kind)
            .and_then(|()| self.guard(path, &parent, before.as_ref(), changed))
        {
            owned::discard(&parent, staged);
            undo(journal)?;
            return Err(e);
        }
        self.point("guarded", path);
        // Only a replace of a file that validation read replaces an entry.
        let replace = kind != Kind::Create && before.is_some();
        match owned::commit(
            &parent,
            staged,
            place.name.as_ref(),
            bytes.as_bytes(),
            replace,
        ) {
            Ok(()) => {}
            Err(owned::CommitError::NotRenamed(e)) => {
                undo(journal)?;
                return Err(match e.kind() {
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::InvalidData => {
                        coded(changed, path)
                    }
                    _ => io(path, e),
                });
            }
            // The staged file is in place. The `pending` entry keeps its staged identity, which
            // proves the write, so the next run's recovery marks it `done`.
            Err(owned::CommitError::Renamed(e)) => return Err(io(path, e)),
        }
        self.point("renamed", path);
        if kind == Kind::Unmerge {
            journal.entries.remove(at);
            held.save(journal)?;
            self.point("deleted", path);
            return Ok(());
        }
        let entry = &mut journal.entries[at];
        entry.state = State::Done;
        entry.prior = None;
        held.save(journal)?;
        self.point("done", path);
        Ok(())
    }

    /// Remove the file or block that the `done` entry of `path` owns: the path checks, then the
    /// identity, then the removal in the documented order.
    fn remove_entry(
        &self,
        held: &Held,
        journal: &mut Journal,
        path: &str,
    ) -> Result<(), AgentsError> {
        let removed = |path| AgentsMessage::RecipeRemoveChanged { path };
        let Some(at) = journal.find(path) else {
            return Ok(());
        };
        let entry = journal.entries[at].clone();
        let Some(owned_id) = entry.owned().cloned() else {
            return Ok(());
        };
        if self.is_protected(path) {
            return Err(coded(
                |path| AgentsMessage::RecipeRemoveProtected { path },
                path,
            ));
        }
        let (place, current) = self.check_path(path)?;
        match &current {
            Current::Absent => {
                // The file is gone already: the removal has nothing left to do.
                journal.entries.remove(at);
                self.prune(journal, &entry.created_dirs);
                return held.save(journal);
            }
            Current::File { id, .. } if *id != owned_id => return Err(coded(removed, path)),
            Current::File { .. } => {}
        }
        if entry.action == Action::Merge {
            let Current::File { bytes, .. } = &current else {
                return Ok(());
            };
            let text = std::str::from_utf8(bytes)
                .map_err(|_| AgentsError::NotUtf8(PathBuf::from(path)))?;
            let rest = block::unmerged(text, Path::new(path))?;
            let keep = rest
                .as_deref()
                .is_some_and(|r| !(entry.created_file && r.trim().is_empty()));
            if keep {
                return self.write(held, journal, path, "", Kind::Unmerge, &current);
            }
        }
        let parent = place.anchor;
        let pending = &mut journal.entries[at];
        pending.prior = Some(Prior {
            action: entry.action,
            staged: entry.staged.clone().unwrap_or_else(|| StagedId {
                name: String::new(),
                id: owned_id.clone(),
            }),
            created_file: entry.created_file,
        });
        pending.action = Action::Remove;
        pending.state = State::Pending;
        pending.before = Some(owned_id.clone());
        pending.staged = None;
        held.save(journal)?;
        self.point("pending", path);
        if let Err(e) = self.guard(path, &parent, Some(&owned_id), removed) {
            journal.entries[at].restore_prior();
            held.save(journal)?;
            return Err(e);
        }
        self.point("guarded", path);
        owned::remove_file_synced(&parent, place.name.as_ref()).map_err(|e| io(path, e))?;
        drop(parent);
        self.point("unlinked", path);
        journal.entries.remove(at);
        self.prune(journal, &entry.created_dirs);
        self.point("pruned", path);
        held.save(journal)?;
        self.point("deleted", path);
        Ok(())
    }

    /// Whether the file at `path` is in the protected set.
    fn is_protected(&self, path: &str) -> bool {
        self.walk(path).is_ok_and(|place| {
            place.missing.is_empty()
                && owned::node_at(&place.anchor, place.name.as_ref())
                    .ok()
                    .flatten()
                    .is_some_and(|n| self.policy.protected.contains(&n.id()))
        })
    }

    /// Remove each directory of `dirs`, deepest first, when it is still the directory setup
    /// created and it is empty. A directory on the way that is now a link stops the walk.
    ///
    /// A directory that is still the one setup created but is not empty, or that could not be
    /// removed, stays owned: its record moves to an entry of `journal` whose path lies below it,
    /// so the removal of that entry prunes it. The caller has already dropped the entry that
    /// held `dirs`, and saves `journal` after this.
    fn prune(&self, journal: &mut Journal, dirs: &[DirId]) {
        for dir in dirs.iter().rev() {
            let Ok(place) = self.walk(&dir.path) else {
                continue;
            };
            if !place.missing.is_empty() {
                continue;
            }
            let ours = owned::node_at(&place.anchor, place.name.as_ref())
                .ok()
                .flatten()
                .is_some_and(|n| n.kind == NodeKind::Dir && n.id() == (dir.device, dir.inode));
            if !ours {
                continue;
            }
            let removed =
                owned::remove_dir_if(&place.anchor, place.name.as_ref(), (dir.device, dir.inode));
            if !matches!(removed, Ok(true)) {
                hand_over(journal, dir);
            }
        }
    }

    /// Resolve every pending entry of the checkout (section 6.5, Recovery). An entry that
    /// recovery cannot prove is `abandoned` and reported in `report`. Before a write or removal
    /// that already happened is finalized, the directory that holds the target is synced, so a
    /// `done` or dropped entry never outlives its rename or unlink.
    ///
    /// # Errors
    /// That sync or a journal save failed. The entry stays `pending` and the caller stops.
    fn recover(
        &self,
        held: &Held,
        journal: &mut Journal,
        report: &mut Report,
    ) -> Result<(), AgentsError> {
        let pending: Vec<String> = journal
            .entries
            .iter()
            .filter(|e| e.state == State::Pending)
            .map(|e| e.path.clone())
            .collect();
        for path in pending {
            let Some(at) = journal.find(&path) else {
                continue;
            };
            let entry = journal.entries[at].clone();
            let place = self.walk(&path).ok();
            // What the path holds now: `None` for nothing, the identity of a regular file, or
            // a marker identity for a link, another entry or a path that no longer walks.
            let id: Option<FileId> = match &place {
                None => Some(FileId::unknown()),
                Some(place) if !place.missing.is_empty() => None,
                Some(place) => match owned::read_target(&place.anchor, place.name.as_ref()) {
                    Ok(Target::Absent) => None,
                    Ok(Target::File { node, bytes }) => Some(FileId::of(&node, &bytes)),
                    Ok(Target::Other(_)) | Err(_) => Some(FileId::unknown()),
                },
            };
            let is_before = id.as_ref() == entry.before.as_ref();
            // The rename or unlink is visible; make it durable before the journal says so.
            let sync = |place: Option<&Place>| match place {
                Some(place) => owned::sync(&place.anchor).map_err(|e| io(&path, e)),
                None => Ok(()),
            };
            let failure = if entry.action == Action::Remove {
                if id.is_none() {
                    sync(place.as_ref())?;
                    journal.entries.remove(at);
                    self.prune(journal, &entry.created_dirs);
                    None
                } else if is_before {
                    journal.entries[at].restore_prior();
                    None
                } else {
                    journal.entries[at].state = State::Abandoned;
                    Some(coded(
                        |path| AgentsMessage::RecipeRemoveChanged { path },
                        &path,
                    ))
                }
            } else {
                let staged = entry.staged.as_ref();
                if id.is_some() && id.as_ref() == staged.map(|s| &s.id) {
                    sync(place.as_ref())?;
                    if entry.action == Action::Unmerge {
                        journal.entries.remove(at);
                    } else {
                        let done = &mut journal.entries[at];
                        done.state = State::Done;
                        done.prior = None;
                    }
                    None
                } else if is_before {
                    if let (Some(place), Some(staged)) = (&place, staged) {
                        discard_temp(place, staged);
                    }
                    if !journal.entries[at].restore_prior() {
                        journal.entries.remove(at);
                    }
                    None
                } else {
                    journal.entries[at].state = State::Abandoned;
                    Some(coded(
                        |path| AgentsMessage::RecipeTargetChanged { path },
                        &path,
                    ))
                }
            };
            held.save(journal)?;
            report.errors.extend(failure);
        }
        Ok(())
    }
}

/// Create the directories `missing` below `anchor`, one component at a time under the handle,
/// and record each with its identity in `created`. The directory that holds the target of
/// `path`.
fn make_parents(
    path: &str,
    mut anchor: Dir,
    missing: &[String],
    created: &mut Vec<DirId>,
) -> Result<Dir, AgentsError> {
    let parts = policy::components(path).map_err(|w| refused(path, w))?;
    let depth = parts.len() - 1 - missing.len();
    for (i, name) in missing.iter().enumerate() {
        let dir = owned::create_dir_nofollow(&anchor, name.as_ref()).map_err(|e| io(path, e))?;
        let node = owned::dir_node(&dir).map_err(|e| io(path, e))?;
        created.push(DirId {
            path: parts[..=depth + i].join("/"),
            device: node.device,
            inode: node.inode,
        });
        anchor = dir;
    }
    Ok(anchor)
}

/// What a write does to its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Create,
    Replace,
    Merge,
    Unmerge,
}

impl Kind {
    /// The journal action of a write of this kind.
    const fn action(self) -> Action {
        match self {
            Self::Create => Action::Create,
            Self::Replace => Action::Replace,
            Self::Merge => Action::Merge,
            Self::Unmerge => Action::Unmerge,
        }
    }
}

/// The bytes a write of `kind` stages over `current`, and the mode they get.
fn staged_bytes(
    current: &Current,
    kind: Kind,
    content: &str,
    path: &str,
) -> Result<(String, u32), AgentsError> {
    match current {
        Current::Absent => Ok((content_for(kind, "", content, path)?, NEW_FILE_MODE)),
        Current::File { mode, bytes, .. } => {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| AgentsError::NotUtf8(PathBuf::from(path)))?;
            Ok((content_for(kind, text, content, path)?, *mode))
        }
    }
}

/// The bytes a write of `kind` stages over the text `text`.
fn content_for(kind: Kind, text: &str, content: &str, path: &str) -> Result<String, AgentsError> {
    match kind {
        Kind::Create | Kind::Replace => Ok(content.to_owned()),
        Kind::Merge => block::merged(text, content, "", Path::new(path)),
        Kind::Unmerge => {
            Ok(block::unmerged(text, Path::new(path))?.unwrap_or_else(|| text.to_owned()))
        }
    }
}

/// Give the record of the created directory `dir` to the first entry that still owns or may own
/// a file below it, parents first. With no such entry the directory holds only files setup did
/// not write, so it is the user's now and its record is dropped.
fn hand_over(journal: &mut Journal, dir: &DirId) {
    let below = format!("{}/", dir.path);
    let Some(heir) = journal
        .entries
        .iter_mut()
        .find(|e| e.state != State::Abandoned && e.path.starts_with(&below))
    else {
        return;
    };
    if !heir.created_dirs.iter().any(|d| d.path == dir.path) {
        heir.created_dirs.push(dir.clone());
        heir.created_dirs
            .sort_by_key(|d| d.path.bytes().filter(|b| *b == b'/').count());
    }
}

/// Put `entry` in the journal in place of the entry of its path, or at the end.
fn put(journal: &mut Journal, entry: Entry) -> usize {
    if let Some(i) = journal.find(&entry.path) {
        journal.entries[i] = entry;
        i
    } else {
        journal.entries.push(entry);
        journal.entries.len() - 1
    }
}

/// Delete the temporary file of `staged` beside the target of `place` while it still holds the
/// staged identity. A temporary file that changed is kept.
fn discard_temp(place: &Place, staged: &StagedId) {
    if !place.missing.is_empty() {
        return;
    }
    if let Ok(Target::File { node, bytes }) =
        owned::read_target(&place.anchor, staged.name.as_ref())
        && FileId::of(&node, &bytes) == staged.id
    {
        // Best effort: a temporary file that stays is harmless, and the next run ignores it.
        let _ = owned::remove_file_synced(&place.anchor, staged.name.as_ref());
    }
}

#[cfg(test)]
mod tests;

fn action_word(action: RecipeAction) -> &'static str {
    match action {
        RecipeAction::Write => "write",
        RecipeAction::Merge => "merge",
        RecipeAction::Remove => "remove",
    }
}

/// The stable id of a check state, which `setup --format json` reports.
const fn state_id(state: BlockState) -> &'static str {
    match state {
        BlockState::Missing => "missing",
        BlockState::Current => "current",
        BlockState::Stale => "stale",
        BlockState::Malformed => "malformed",
        BlockState::Disabled => "disabled",
    }
}

fn line(word: &str, path: &str) -> String {
    AgentsText::RecipePlanLine {
        action: word.to_owned(),
        path: slopvac_sanitize::line(path),
    }
    .to_string()
}
