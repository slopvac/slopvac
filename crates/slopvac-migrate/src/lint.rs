//! The [`Linter`] over `slopvac-engine`.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use slopvac_engine::discover::FileKind;
use slopvac_engine::{Engine, Input, Settings};
use slopvac_model::{Notice, NoticeLevel};
use slopvac_rules::RuleSet;

use crate::capped::{Capped, Listed};
use crate::config::{Bounds, Layers};
use crate::limits::{Budget, Kind, Limits};
use crate::messages::MigrateText;
use crate::walk::discover;
use crate::{Error, Finding, Linter, Phase};

/// The config file name that 3.0 reads.
const CONFIG_NAME: &str = "slopvac.toml";

/// What a loaded config resolves for one document.
#[derive(Debug)]
#[non_exhaustive]
pub struct DocumentSettings {
    /// The engine settings of the document.
    pub settings: Settings,
    /// The genre that the document itself declares, when the config's front matter policy
    /// allows it and the declaration is valid. The engine reads the document under the same
    /// genre that the settings came from.
    pub declared_genre: Option<String>,
}

impl DocumentSettings {
    /// Settings with no declared genre.
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            declared_genre: None,
        }
    }

    /// The same settings for a document that declares `genre`.
    #[must_use]
    pub fn with_declared_genre(mut self, genre: Option<String>) -> Self {
        self.declared_genre = genre;
        self
    }
}

/// The settings of one document under a loaded config, from the path of the document
/// relative to the config's directory and its text. The text carries the document's own
/// `slopvac:` block and inline directives, which a lint run reads too.
pub type SettingsOf<'a> = Box<dyn Fn(&Path, &str) -> Result<DocumentSettings, Error> + 'a>;

/// Turns a 3.0 config into engine settings, the way `slopvac lint` resolves it.
///
/// The CLI implements it over its own resolver, so migrate and lint share one bridge from a
/// config to the engine.
pub trait Configure {
    /// Check the config of `root`, the comparison root, before any document is read. A lint
    /// run takes its whole-run settings, such as its plugin set, from its root config, so the
    /// check runs on every comparison, even when each document has a nearer config.
    ///
    /// `config` is the text of `root/slopvac.toml` on the side being compared, or `None`
    /// when the root has no config.
    ///
    /// # Errors
    /// [`Error::Lint`] when the comparison cannot read the project as a lint run from `root`
    /// does, such as a root config that lists synced plugins, which the comparison does not
    /// load. A file that [`Layers`] refuses stops the comparison with that refusal.
    ///
    /// Every file that the config extends is read through `layers`, and no other way.
    fn check_root(
        &self,
        root: &Path,
        config: Option<&str>,
        layers: &mut Layers<'_>,
    ) -> Result<(), Error>;

    /// Load the config of `dir` and return the settings of each document under it.
    ///
    /// `config` is the text of `dir/slopvac.toml`. With `None`, the documents of `dir` take
    /// the core defaults.
    ///
    /// # Errors
    /// [`Error::Lint`] when the config does not load, names a category or style that is not
    /// shipped, or builds settings that fail validation. A file that [`Layers`] refuses stops
    /// the comparison with that refusal.
    ///
    /// Every file that the config extends is read through `layers`, and no other way.
    fn load<'a>(
        &'a self,
        dir: &Path,
        config: Option<&str>,
        layers: &mut Layers<'_>,
    ) -> Result<SettingsOf<'a>, Error>;
}

/// Lints the Markdown and MDX documents of a project with the engine.
///
/// Each document takes the settings of the nearest `slopvac.toml` at or below the project
/// root, through [`Configure`]. Before any document, [`Configure::check_root`] checks the
/// root config, whose whole-run settings hold for every document. A config in the overlay
/// replaces the one on disk, so the
/// before side reads what each 2.x config meant and the after side reads the migrated
/// configs. A document in the overlay replaces its text on disk the same way, so the before
/// side reads each 2.x directive under its 3.0 id. Files under
/// [`crate::BACKUP_DIR`], at any depth, are never linted, and neither is a nested repository
/// below the root. Through [`Linter::lint_selected`] it reads only the documents that the
/// plan selected. A document the engine cannot
/// read, or one it could not check in full, fails the lint.
pub struct EngineLinter {
    sets: OnceLock<Vec<Arc<RuleSet>>>,
    loader: Option<RuleLoader>,
    configure: Box<dyn Configure>,
    limits: Limits,
}

/// Builds the rule sets of a deferred [`EngineLinter`].
pub type RuleLoader = Box<dyn Fn() -> Result<Vec<RuleSet>, Error> + Send + Sync>;

impl EngineLinter {
    /// An engine over `sets`, with settings from `configure`.
    #[must_use]
    pub fn new(sets: Vec<RuleSet>, configure: Box<dyn Configure>) -> Self {
        let cell = OnceLock::new();
        let _ = cell.set(sets.into_iter().map(Arc::new).collect());
        Self {
            sets: cell,
            loader: None,
            configure,
            limits: Limits::default(),
        }
    }

    /// An engine whose rule sets `loader` builds at the first lint of a document, and not
    /// before. A run that never lints, such as `migrate --restore` or an empty plan, builds
    /// none.
    #[must_use]
    pub fn deferred(loader: RuleLoader, configure: Box<dyn Configure>) -> Self {
        Self {
            sets: OnceLock::new(),
            loader: Some(loader),
            configure,
            limits: Limits::default(),
        }
    }

    /// The rule sets, built on first use when the linter is deferred.
    fn sets(&self) -> Result<Vec<Arc<RuleSet>>, Error> {
        if let Some(sets) = self.sets.get() {
            return Ok(sets.clone());
        }
        let built = match &self.loader {
            Some(load) => load()?.into_iter().map(Arc::new).collect(),
            None => Vec::new(),
        };
        Ok(self.sets.get_or_init(|| built).clone())
    }

    /// The same linter under other per-run limits.
    #[must_use]
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
}

impl std::fmt::Debug for EngineLinter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineLinter").finish_non_exhaustive()
    }
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// `path` with its directory resolved, for a file that may not exist yet.
fn canonical_file(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => canonical(dir).join(name),
        _ => canonical(path),
    }
}

/// The first warning-level notice, as a failure: part of the document was not checked.
fn unchecked(label: &str, notices: &[Notice]) -> Result<(), Error> {
    match notices.iter().find(|n| n.level == NoticeLevel::Warning) {
        Some(n) => Err(Error::Lint(
            MigrateText::LintNotFullyChecked {
                label: label.to_owned(),
                code: n.code.as_str().to_owned(),
                message: n.message.as_str().to_owned(),
            }
            .to_string(),
        )),
        None => Ok(()),
    }
}

/// One document to lint: its label, kind, text and resolved path, and its path relative to
/// the directory of its config when a config covers it.
struct Doc {
    label: String,
    kind: FileKind,
    text: String,
    path: PathBuf,
    rel: Option<String>,
    declared_genre: Option<String>,
}

impl Doc {
    /// The engine input. A document under a config carries its path relative to that
    /// config, which `[[genres]]` and override patterns match, as in `slopvac lint`.
    fn input(&self) -> Input<'_> {
        let input = match self.kind {
            FileKind::Mdx => Input::mdx(&self.label, &self.text),
            _ => Input::markdown(&self.label, &self.text),
        };
        let input = match &self.rel {
            Some(rel) => input.with_relative_path(rel),
            None => input,
        };
        match &self.declared_genre {
            Some(genre) => input.with_declared_genre(genre),
            None => input,
        }
    }
}

/// `rel` with `/` between its components, the form config patterns match.
fn slash_path(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

impl EngineLinter {
    /// The settings of each document, from the nearest config at or below `base`. Each
    /// document under a config gets its path relative to that config.
    fn settings_of(
        &self,
        base: &Path,
        docs: &mut [Doc],
        configs: &HashMap<PathBuf, String>,
        layers: &mut Layers<'_>,
    ) -> Result<Vec<Settings>, Error> {
        let mut loaded: HashMap<PathBuf, SettingsOf<'_>> = HashMap::new();
        let mut out = Vec::with_capacity(docs.len());
        for doc in docs.iter_mut() {
            let dir = doc
                .path
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(base))
                .find(|dir| configs.contains_key(&dir.join(CONFIG_NAME)))
                .unwrap_or(base)
                .to_owned();
            if !loaded.contains_key(&dir) {
                let config = configs.get(&dir.join(CONFIG_NAME)).map(String::as_str);
                let of = self.configure.load(&dir, config, layers)?;
                loaded.insert(dir.clone(), of);
            }
            let rel = doc.path.strip_prefix(&dir).unwrap_or(&doc.path).to_owned();
            let found = loaded[&dir](&rel, &doc.text)?;
            doc.declared_genre = found.declared_genre;
            out.push(found.settings);
            if configs.contains_key(&dir.join(CONFIG_NAME)) {
                doc.rel = Some(slash_path(&rel));
            }
        }
        Ok(out)
    }
}

impl Linter for EngineLinter {
    fn lint(
        &self,
        root: &Path,
        _phase: Phase,
        overlay: &[(PathBuf, String)],
    ) -> Result<Vec<Finding>, Error> {
        self.lint_in(root, overlay, None)
    }

    fn lint_selected(
        &self,
        root: &Path,
        _phase: Phase,
        overlay: &[(PathBuf, String)],
        documents: &[PathBuf],
    ) -> Result<Vec<Finding>, Error> {
        self.lint_in(root, overlay, Some(documents))
    }
}

impl EngineLinter {
    /// Lint the documents of the walk of `root`, or only those in `selected`, paths
    /// relative to `root`.
    fn lint_in(
        &self,
        root: &Path,
        overlay: &[(PathBuf, String)],
        selected: Option<&[PathBuf]>,
    ) -> Result<Vec<Finding>, Error> {
        let base = canonical(root);
        // The comparison reads each file that an `extends` entry names within the bounds
        // that the planner reads it in.
        let bounds = Bounds::of(base.clone());
        let mut budget = Budget::new(self.limits);
        // The planner reports what discovery excludes; the lint only needs the documents.
        let found = discover(root, &mut budget, &mut Capped::new(Listed::Warnings))?;
        let replaced: HashMap<PathBuf, &str> = overlay
            .iter()
            .map(|(path, text)| (canonical_file(path), text.as_str()))
            .collect();
        let mut configs: HashMap<PathBuf, String> = HashMap::new();
        for (path, text) in &replaced {
            if path.file_name().is_some_and(|n| n == CONFIG_NAME) && path.starts_with(&base) {
                let shown = root.join(path.strip_prefix(&base).unwrap_or(path));
                budget.check_text(&shown, Kind::Config, text)?;
                configs.insert(path.clone(), (*text).to_owned());
            }
        }
        // The root config sets what holds for the whole run, whichever config each document
        // takes its settings from. Lint follows a symlinked root config and the walk does not,
        // so the comparison cannot read that run and stops as incomplete. The check runs before
        // the read, so a dangling link gets this error and not a read error.
        if std::fs::symlink_metadata(base.join(CONFIG_NAME))
            .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(crate::messages::config_symlink(CONFIG_NAME));
        }
        for dir in found.dirs.iter().filter(|d| d.main) {
            if let Entry::Vacant(slot) = configs.entry(canonical(&dir.path).join(CONFIG_NAME)) {
                let path = slot.key();
                let shown = root.join(path.strip_prefix(&base).unwrap_or(path));
                let text = budget.read(path, Kind::Config).map_err(|e| e.at(&shown))?;
                slot.insert(text);
            }
        }
        let root_path = base.join(CONFIG_NAME);
        let root_config = configs.get(&root_path).map(String::as_str);
        self.configure
            .check_root(&base, root_config, &mut Layers::new(&bounds, &mut budget))?;
        let chosen: Option<HashSet<PathBuf>> =
            selected.map(|docs| docs.iter().map(|d| root.join(d)).collect());
        let mut docs = Vec::new();
        for (file, kind) in found.docs {
            if chosen.as_ref().is_some_and(|c| !c.contains(&file)) {
                continue;
            }
            let path = canonical(&file);
            let label = path.strip_prefix(&base).unwrap_or(&path).to_owned();
            let shown = root.join(&label);
            let text = match replaced.get(&path) {
                Some(text) => {
                    budget.check_text(&shown, Kind::Document, text)?;
                    (*text).to_owned()
                }
                None => budget
                    .read(&path, Kind::Document)
                    .map_err(|e| e.at(&shown))?,
            };
            docs.push(Doc {
                label: label.display().to_string(),
                kind,
                text,
                path,
                rel: None,
                declared_genre: None,
            });
        }
        let settings = self.settings_of(
            &base,
            &mut docs,
            &configs,
            &mut Layers::new(&bounds, &mut budget),
        )?;
        // One engine per distinct settings, as `slopvac lint` groups its files.
        let mut groups: BTreeMap<String, (Settings, Vec<usize>)> = BTreeMap::new();
        for (index, s) in settings.into_iter().enumerate() {
            groups
                .entry(format!("{s:?}"))
                .or_insert_with(|| (s, Vec::new()))
                .1
                .push(index);
        }
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for (settings, indexes) in groups.into_values() {
            let engine = Engine::new_shared(self.sets()?, settings).map_err(Error::LintEngine)?;
            let inputs: Vec<Input<'_>> = indexes.iter().map(|&i| docs[i].input()).collect();
            for (result, &i) in engine.lint_all(&inputs).into_iter().zip(&indexes) {
                let label = &docs[i].label;
                let doc = result.map_err(|source| Error::LintDocument {
                    label: label.clone(),
                    source,
                })?;
                unchecked(label, &doc.unchecked)?;
                for finding in doc.findings {
                    *counts.entry(finding.rule_id().to_string()).or_default() += 1;
                }
            }
        }
        Ok(counts
            .into_iter()
            .map(|(rule, count)| Finding { rule, count })
            .collect())
    }
}
