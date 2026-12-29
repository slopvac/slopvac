//! The [`Linter`] over `slopvac-engine`.

use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use slopvac_engine::discover::FileKind;
use slopvac_engine::{Engine, Input, Settings};
use slopvac_model::{Notice, NoticeLevel};
use slopvac_rules::RuleSet;
use slopvac_terms::{Blocklist, TermsError, TermsFile};

use crate::above::configs_above;
use crate::capped::{Capped, Listed};
use crate::config::{Bounds, Layers};
use crate::limits::{Budget, Kind, Limits};
use crate::messages::MigrateText;
use crate::walk::{Tree, capped_by_home, discover, enclosing_dirs, extend, is_ceiling};
use crate::{Error, Finding, Linter, Phase};

/// The config file name that 3.0 reads.
const CONFIG_NAME: &str = "slopvac.toml";

/// What 2.x ran on a document that no config covered: the `normal` profile. The before side
/// reads such a document under this config, since 3.0 core defaults are not what 2.x did.
/// The empty `terms.files` list replaces the default `.slopvac/terms.toml`, which a document
/// under no config does not read (config.md, section 2, rule 4): the file is not this config's.
const LEGACY_DEFAULT: &str = "schema_version = 3\nprofile = \"normal\"\nstyles = [\"core:legacy-normal\"]\n\n[terms]\nfiles = []\n";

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
    /// Whether the `exclude` list of the config leaves the document out of the lint.
    pub excluded: bool,
    /// What the engine of the document takes besides its settings, such as the terms files
    /// and blocklists of its config. Documents with equal settings and equal keys share one
    /// engine, which [`Configure::engine`] builds.
    pub engine_key: String,
}

impl DocumentSettings {
    /// Settings with no declared genre.
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            declared_genre: None,
            excluded: false,
            engine_key: String::new(),
        }
    }

    /// The same settings for a document that its config excludes.
    #[must_use]
    pub fn with_excluded(mut self, excluded: bool) -> Self {
        self.excluded = excluded;
        self
    }

    /// The same settings with the key of the engine that [`Configure::engine`] builds.
    #[must_use]
    pub fn with_engine_key(mut self, key: String) -> Self {
        self.engine_key = key;
        self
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

/// Whether the config of a directory excludes a document, from its path relative to that
/// directory.
pub type ExcludeFn<'a> = Box<dyn Fn(&Path) -> bool + 'a>;

/// Turns a 3.0 config into engine settings, the way `slopvac lint` resolves it.
///
/// The CLI implements it over its own resolver, so migrate and lint share one bridge from a
/// config to the engine.
pub trait Configure {
    /// Check the config that sets the run of `root`, the comparison root, before any document
    /// is read. A lint run takes its whole-run settings, such as its plugin set, from that
    /// config, so the check runs on every comparison, even when each document has a nearer
    /// config. The comparison also checks each config that covers a document this way, before
    /// that config loads, because a data-plugin run loads each input's own plugins.
    ///
    /// `config_dir` is the directory of that config: `root` when it holds one, else the
    /// directory of the config above it that `slopvac lint` finds. Its `extends` paths resolve
    /// from `config_dir`, and a diagnostic shows each path relative to `root`.
    ///
    /// `config` is the text of `config_dir/slopvac.toml` on the side being compared, or `None`
    /// when no config sets the run.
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
        config_dir: &Path,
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

    /// Whether the `exclude` list of the config of `dir` leaves a document out, asked before
    /// the document is read, so that an excluded document never counts against the run's
    /// limits. `config` is as in [`Configure::load`]. The default returns `None`, and the
    /// linter then reads every document and asks [`DocumentSettings::excluded`].
    ///
    /// # Errors
    /// [`Error::Lint`] when the config does not load. A file that [`Layers`] refuses stops
    /// the comparison with that refusal.
    ///
    /// Every file that the config extends is read through `layers`, and no other way.
    fn exclude_fn<'a>(
        &'a self,
        dir: &Path,
        config: Option<&str>,
        layers: &mut Layers<'_>,
    ) -> Result<Option<ExcludeFn<'a>>, Error> {
        let _ = (dir, config, layers);
        Ok(None)
    }

    /// As [`Configure::exclude_fn`], for a config that encloses the nearest config of the
    /// document. Lint skips an enclosing config that fails to load, and the configs above it
    /// still add theirs (`docs/contract/config.md`, section 2, rule 8), so an implementation
    /// returns `None` for it. The default is [`Configure::exclude_fn`].
    ///
    /// # Errors
    /// A file that [`Layers`] refuses, which stops the comparison as for the nearest config.
    fn enclosing_exclude_fn<'a>(
        &'a self,
        dir: &Path,
        config: Option<&str>,
        layers: &mut Layers<'_>,
    ) -> Result<Option<ExcludeFn<'a>>, Error> {
        self.exclude_fn(dir, config, layers)
    }

    /// The engine for documents that share `settings` and the engine `key` of their
    /// [`DocumentSettings`], with the terms and blocklists of their config. `read` reads a
    /// file of the comparison: the text that the overlay gives it, or the file on disk. Every
    /// read counts against the byte limit of the run, once per file, and every name that
    /// reaches one file gets the same [`TermsText`]. A failure names a file against `root`,
    /// the migration root. The default builds no engine, and the linter builds one from its
    /// rule sets and `settings` alone.
    ///
    /// # Errors
    /// [`Error::Lint`] when a terms file or blocklist does not load, and the error of `read`
    /// when a file is over a cap or the run's limit.
    fn engine(
        &self,
        key: &str,
        settings: &Settings,
        root: &Path,
        read: &dyn Fn(&Path) -> Result<Rc<TermsText>, Error>,
    ) -> Result<Option<Engine>, Error> {
        let _ = (key, settings, root, read);
        Ok(None)
    }

    /// How a failure to read the terms file or blocklist at `path` names it, when the path
    /// must not show as it is: a URL that a config names as a file shows with its credentials
    /// redacted. The linter asks it for every failed read of such a file. `None`, the default,
    /// shows `path` as any other file of the run.
    fn terms_label(&self, path: &Path) -> Option<String> {
        let _ = path;
        None
    }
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
    /// The canonical home directory where every config lookup ends, or `None`.
    home: Option<PathBuf>,
}

/// Builds the rule sets of a deferred [`EngineLinter`].
pub type RuleLoader = Box<dyn Fn() -> Result<Vec<Arc<RuleSet>>, Error> + Send + Sync>;

impl EngineLinter {
    /// An engine over `sets`, owned or shared, with settings from `configure`.
    #[must_use]
    pub fn new<S: Into<Arc<RuleSet>>>(sets: Vec<S>, configure: Box<dyn Configure>) -> Self {
        let cell = OnceLock::new();
        let _ = cell.set(sets.into_iter().map(Into::into).collect());
        Self {
            sets: cell,
            loader: None,
            configure,
            limits: Limits::default(),
            home: slopvac_config::discover::home_ceiling(),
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
            home: slopvac_config::discover::home_ceiling(),
        }
    }

    /// The rule sets, built on first use when the linter is deferred.
    fn sets(&self) -> Result<Vec<Arc<RuleSet>>, Error> {
        if let Some(sets) = self.sets.get() {
            return Ok(sets.clone());
        }
        let built = match &self.loader {
            Some(load) => load()?,
            None => Vec::new(),
        };
        Ok(self.sets.get_or_init(|| built).clone())
    }

    /// The same linter with `home`, a canonical directory, as the end of every config lookup
    /// in place of the one `HOME` names, for a caller that cannot set the environment of its
    /// process. `None` means no ceiling.
    #[must_use]
    pub fn with_home(mut self, home: Option<PathBuf>) -> Self {
        self.home = home;
        self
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

/// A terms file or blocklist that one comparison read. Every name that reaches the file, a
/// link included, shares this one value: the text, read and charged against the run once, and
/// what was parsed from it, parsed once.
#[derive(Debug)]
pub struct TermsText {
    text: String,
    terms: RefCell<Option<TermsFile>>,
    /// The blocklists parsed from the text, by the format that the name gave.
    blocklists: RefCell<HashMap<String, Blocklist>>,
}

impl TermsText {
    fn new(text: String) -> Self {
        Self {
            text,
            terms: RefCell::new(None),
            blocklists: RefCell::new(HashMap::new()),
        }
    }

    /// The text of the file.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The terms file that `parse` reads from the text. `parse` runs at the first call that
    /// succeeds; later calls get its result.
    ///
    /// # Errors
    /// The error of `parse`.
    pub fn terms(
        &self,
        parse: impl FnOnce(&str) -> Result<TermsFile, TermsError>,
    ) -> Result<TermsFile, TermsError> {
        if let Some(parsed) = self.terms.borrow().as_ref() {
            return Ok(parsed.clone());
        }
        let parsed = parse(&self.text)?;
        *self.terms.borrow_mut() = Some(parsed.clone());
        Ok(parsed)
    }

    /// The blocklist in `format` that `parse` reads from the text. `parse` runs at the first
    /// call for `format` that succeeds; later calls get its result.
    ///
    /// # Errors
    /// The error of `parse`.
    pub fn blocklist(
        &self,
        format: &str,
        parse: impl FnOnce(&str) -> Result<Blocklist, TermsError>,
    ) -> Result<Blocklist, TermsError> {
        if let Some(parsed) = self.blocklists.borrow().get(format) {
            return Ok(parsed.clone());
        }
        let parsed = parse(&self.text)?;
        self.blocklists
            .borrow_mut()
            .insert(format.to_owned(), parsed.clone());
        Ok(parsed)
    }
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
    /// The directory of the config that covers the document, when one does.
    dir: Option<PathBuf>,
    /// The directory the settings come from when no config covers the document: the home
    /// directory when the lookup ended there, so a config above it does not apply, else the
    /// migration root.
    fallback: PathBuf,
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

/// The nearest directory at or below `base` that holds a config, for the document at `path`.
/// The search ends after the home directory `home`, as for lint.
fn nearest_config(
    base: &Path,
    path: &Path,
    home: Option<&Path>,
    configs: &HashMap<PathBuf, String>,
) -> Option<PathBuf> {
    enclosing_dirs(path, base, home)
        .find(|dir| configs.contains_key(&dir.join(CONFIG_NAME)))
        .map(Path::to_owned)
}

/// The text of the document at `path`: its text in the overlay, or else its file, checked
/// against and charged to `budget`. `shown` names it in an error.
fn document_text(
    replaced: &HashMap<PathBuf, &str>,
    path: &Path,
    shown: &Path,
    budget: &mut Budget,
) -> Result<String, Error> {
    match replaced.get(path) {
        Some(text) => {
            budget.check_text(shown, Kind::Document, text)?;
            Ok((*text).to_owned())
        }
        None => budget.read(path, Kind::Document).map_err(|e| e.at(shown)),
    }
}

/// The directory of the config that covers `path`: the nearest one at or below `base` up to
/// the home directory, else the one above `base` unless the lookup ended at the home directory.
fn covering_dir(
    bounds: &Bounds,
    path: &Path,
    home: Option<&Path>,
    above: &mut Above,
    configs: &mut HashMap<PathBuf, String>,
    budget: &mut Budget,
) -> Result<Option<PathBuf>, Error> {
    let base = &bounds.base;
    match nearest_config(base, path, home, configs) {
        Some(near) => Ok(Some(near)),
        None if capped_by_home(path, base, home) => Ok(None),
        None => above_dir(bounds, home, above, configs, budget),
    }
}

/// The directories of the configs at or below `base` that enclose the config of `near`,
/// nearest first: the walk that found `near` goes on up from it, as lint's does, and ends at a
/// repository root or the home directory. A config above `base` is read only for a document
/// that no config at or below `base` covers; the configs above `base` add their `exclude` apart.
fn enclosing_config_dirs(
    base: &Path,
    near: &Path,
    home: Option<&Path>,
    configs: &HashMap<PathBuf, String>,
) -> Vec<PathBuf> {
    let mut chain = Vec::new();
    let mut current = near.to_owned();
    while !is_ceiling(&current, home) {
        let Some(next) = nearest_config(base, &current, home, configs) else {
            break;
        };
        current.clone_from(&next);
        chain.push(next);
    }
    chain
}

/// The directory that gives the settings of `path` when no config covers it: the home
/// directory when the lookup for `path` ended there, else `base`.
fn uncovered_dir(base: &Path, path: &Path, home: Option<&Path>) -> PathBuf {
    match home {
        Some(h) if capped_by_home(path, base, home) => h.to_owned(),
        _ => base.to_owned(),
    }
}

/// What the search for the configs above the root has found so far.
#[derive(Default)]
struct Above {
    searched: bool,
    /// The directories of the configs above the root that were read, nearest first.
    dirs: Vec<PathBuf>,
    /// The nearest config above the root: its directory, or why it could not be read.
    nearest: Option<Result<PathBuf, Error>>,
}

/// Search for the configs above `base` on the first call, as [`configs_above`] finds and
/// reads them, and remember them in `above`. The text of each one read joins `configs`.
fn search_above(
    bounds: &Bounds,
    home: Option<&Path>,
    above: &mut Above,
    configs: &mut HashMap<PathBuf, String>,
    budget: &mut Budget,
) -> Result<(), Error> {
    if above.searched {
        return Ok(());
    }
    above.searched = true;
    for (i, found) in configs_above(bounds, home, budget)?
        .configs
        .into_iter()
        .enumerate()
    {
        let read = found.text.map(|text| {
            configs.insert(found.dir.join(CONFIG_NAME), text);
            above.dirs.push(found.dir.clone());
            found.dir
        });
        if i == 0 {
            above.nearest = Some(read);
        }
    }
    Ok(())
}

/// The directories of the configs above `base` that were read, nearest first. One that could
/// not be read encloses a nearer config or is the nearest for a document under none; lint
/// skips it in the first case and the second fails in [`above_dir`].
fn above_dirs<'a>(
    bounds: &Bounds,
    home: Option<&Path>,
    above: &'a mut Above,
    configs: &mut HashMap<PathBuf, String>,
    budget: &mut Budget,
) -> Result<&'a [PathBuf], Error> {
    search_above(bounds, home, above, configs, budget)?;
    Ok(&above.dirs)
}

/// The directory of the nearest config above `base`.
///
/// # Errors
/// Why that config could not be read, as lint fails on it, and those of [`configs_above`].
fn above_dir(
    bounds: &Bounds,
    home: Option<&Path>,
    above: &mut Above,
    configs: &mut HashMap<PathBuf, String>,
    budget: &mut Budget,
) -> Result<Option<PathBuf>, Error> {
    search_above(bounds, home, above, configs, budget)?;
    match above.nearest.take() {
        Some(Ok(dir)) => {
            above.nearest = Some(Ok(dir.clone()));
            Ok(Some(dir))
        }
        Some(Err(e)) => Err(e),
        None => Ok(None),
    }
}

/// The directory of the config that sets what holds for the run of `base`: `base` when it
/// holds a config, else the directory of the config above it. When neither exists, `base`.
fn run_root_dir(
    bounds: &Bounds,
    home: Option<&Path>,
    above: &mut Above,
    configs: &mut HashMap<PathBuf, String>,
    budget: &mut Budget,
) -> Result<PathBuf, Error> {
    let base = &bounds.base;
    if configs.contains_key(&base.join(CONFIG_NAME)) {
        return Ok(base.to_owned());
    }
    Ok(above_dir(bounds, home, above, configs, budget)?.unwrap_or_else(|| base.to_owned()))
}

/// The text of the config of `dir` on one side: 2.x gave a document under no config the
/// `normal` profile, so the before side reads that config for it.
fn config_text<'a>(
    configs: &'a HashMap<PathBuf, String>,
    dir: &Path,
    covered: bool,
    phase: Phase,
) -> Option<&'a str> {
    match configs.get(&dir.join(CONFIG_NAME)).map(String::as_str) {
        None if !covered && phase == Phase::Before => Some(LEGACY_DEFAULT),
        found => found,
    }
}

impl EngineLinter {
    /// The settings of each document, from the config in `Doc::dir`, the nearest one at or
    /// below the root or else the one above it. Each document under a config gets its path
    /// relative to that config.
    ///
    /// A config that covers a document is checked as the root config is (`check_root`) before
    /// it loads: lint loads the plugins that each input's own config lists in a data-plugin
    /// run, so a nested `[[plugins]]` list stops the comparison as the root's does.
    fn settings_of(
        &self,
        base: &Path,
        docs: &mut [Doc],
        configs: &HashMap<PathBuf, String>,
        phase: Phase,
        layers: &mut Layers<'_>,
    ) -> Result<Vec<DocumentSettings>, Error> {
        let mut loaded: HashMap<PathBuf, SettingsOf<'_>> = HashMap::new();
        let mut out = Vec::with_capacity(docs.len());
        for doc in docs.iter_mut() {
            let covered = doc.dir.is_some();
            let dir = doc.dir.clone().unwrap_or_else(|| doc.fallback.clone());
            if !loaded.contains_key(&dir) {
                let config = config_text(configs, &dir, covered, phase);
                if covered {
                    self.configure.check_root(base, &dir, config, layers)?;
                }
                let of = self.configure.load(&dir, config, layers)?;
                loaded.insert(dir.clone(), of);
            }
            let rel = doc.path.strip_prefix(&dir).unwrap_or(&doc.path).to_owned();
            let found = loaded[&dir](&rel, &doc.text)?;
            doc.declared_genre.clone_from(&found.declared_genre);
            out.push(found);
            if covered {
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
        phase: Phase,
        overlay: &[(PathBuf, String)],
    ) -> Result<Vec<Finding>, Error> {
        self.lint_in(root, phase, overlay, None)
    }

    fn lint_selected(
        &self,
        root: &Path,
        phase: Phase,
        overlay: &[(PathBuf, String)],
        documents: &[PathBuf],
    ) -> Result<Vec<Finding>, Error> {
        self.lint_in(root, phase, overlay, Some(documents))
    }
}

/// The walk of `root`, with the held built-in directories that `selected` documents lie in
/// opened ([`reopen`]).
fn walk_of(root: &Path, selected: Option<&[PathBuf]>, budget: &mut Budget) -> Result<Tree, Error> {
    let mut found = discover(root, budget, &mut Capped::new(Listed::Warnings))?;
    if let Some(documents) = selected {
        reopen(root, documents, &mut found, budget)?;
    }
    Ok(found)
}

/// Open each built-in directory that the walk held back and that holds a selected document, and
/// those below it: the planner selected the document because a config re-includes the
/// directory, so the comparison reads it as lint does. The directories above the selected
/// documents are indexed once, and each held directory is looked up once, in the order the
/// walk held it; one that an opened directory holds comes later in that order.
fn reopen(
    root: &Path,
    selected: &[PathBuf],
    tree: &mut Tree,
    budget: &mut Budget,
) -> Result<(), Error> {
    let mut holding = HashSet::new();
    for doc in selected {
        let path = root.join(doc);
        for dir in path.ancestors().skip(1).take_while(|dir| *dir != root) {
            #[cfg(test)]
            crate::walk::held_checked();
            holding.insert(dir.to_owned());
        }
    }
    let mut warnings = Capped::new(Listed::Warnings);
    let mut decided = 0;
    while let Some(held) = tree.held.get(decided).cloned() {
        decided += 1;
        #[cfg(test)]
        crate::walk::held_checked();
        if holding.contains(&held) {
            extend(root, &held, budget, &mut warnings, tree)?;
        }
    }
    Ok(())
}

impl EngineLinter {
    /// Lint the documents of the walk of `root`, or only those in `selected`, paths
    /// relative to `root`.
    fn lint_in(
        &self,
        root: &Path,
        phase: Phase,
        overlay: &[(PathBuf, String)],
        selected: Option<&[PathBuf]>,
    ) -> Result<Vec<Finding>, Error> {
        let base = canonical(root);
        // The comparison reads each file that an `extends` entry names within the bounds
        // that the planner reads it in.
        let bounds = Bounds::of(base.clone());
        let mut budget = Budget::new(self.limits);
        // The planner reports what discovery excludes; the lint only needs the documents.
        let found = walk_of(root, selected, &mut budget)?;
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
        // When the root lacks a config of its own, the config above it sets the run, so that
        // config is the one to check. `configs_above` reads it without blocking or following a
        // link. Its `extends` paths resolve from its own directory, and `Layers` reads every
        // file they name within the bounds of the migration root.
        let mut above = Above::default();
        let root_dir = run_root_dir(
            &bounds,
            self.home.as_deref(),
            &mut above,
            &mut configs,
            &mut budget,
        )?;
        let root_config = configs.get(&root_dir.join(CONFIG_NAME)).map(String::as_str);
        self.configure.check_root(
            &base,
            &root_dir,
            root_config,
            &mut Layers::new(&bounds, &mut budget),
        )?;
        let chosen: Option<HashSet<PathBuf>> =
            selected.map(|docs| docs.iter().map(|d| root.join(d)).collect());
        let mut docs = Vec::new();
        let mut exclude_fns: HashMap<(PathBuf, bool), Option<ExcludeFn<'_>>> = HashMap::new();
        for (file, kind) in found.docs {
            if chosen.as_ref().is_some_and(|c| !c.contains(&file)) {
                continue;
            }
            let path = canonical(&file);
            let label = path.strip_prefix(&base).unwrap_or(&path).to_owned();
            let shown = root.join(&label);
            let home = self.home.as_deref();
            let dir = covering_dir(&bounds, &path, home, &mut above, &mut configs, &mut budget)?;
            // A document that its config excludes is never read: it cannot fail the lint or
            // count against the run's limits. The `exclude` of every config that encloses its
            // config reaches it too, as for lint (`docs/contract/config.md`, section 2, rule 8),
            // and is asked first: a nested config cannot undo it.
            // An enclosing config that fails to load adds no `exclude`, as lint skips it; the
            // nearest one that fails stops the comparison.
            let enclosing = self.enclosing_dirs(
                &path,
                &base,
                dir.as_ref(),
                &bounds,
                &mut above,
                &mut configs,
                &mut budget,
            )?;
            let mut layers = Layers::new(&bounds, &mut budget);
            let roles = [(enclosing.as_slice(), false), (dir.as_slice(), true)];
            if self.excluded(
                &roles,
                &path,
                &configs,
                phase,
                &mut exclude_fns,
                &mut layers,
            )? {
                continue;
            }
            let text = document_text(&replaced, &path, &shown, &mut budget)?;
            let fallback = uncovered_dir(&base, &path, home);
            docs.push(Doc {
                label: label.display().to_string(),
                kind,
                text,
                path,
                rel: None,
                declared_genre: None,
                fallback,
                dir,
            });
        }
        let settings = self.settings_of(
            &base,
            &mut docs,
            &configs,
            phase,
            &mut Layers::new(&bounds, &mut budget),
        )?;
        self.lint_groups(&base, &docs, settings, &replaced, budget)
    }

    /// The directories of the configs that enclose the config at `dir`, nearest first, plus
    /// those above the migration root unless `home` caps the document at `path` below them.
    #[allow(
        clippy::too_many_arguments,
        reason = "the run state that lint_in threads through every config read"
    )]
    fn enclosing_dirs(
        &self,
        path: &Path,
        base: &Path,
        dir: Option<&PathBuf>,
        bounds: &Bounds,
        above: &mut Above,
        configs: &mut HashMap<PathBuf, String>,
        budget: &mut Budget,
    ) -> Result<Vec<PathBuf>, Error> {
        let home = self.home.as_deref();
        let mut enclosing = match dir {
            Some(dir) => enclosing_config_dirs(base, dir, home, configs),
            None => Vec::new(),
        };
        if !capped_by_home(path, base, home) {
            let all = above_dirs(bounds, home, above, configs, budget)?;
            enclosing.extend(all.iter().filter(|d| Some(*d) != dir).cloned());
        }
        Ok(enclosing)
    }

    /// Whether the `exclude` of a config in `roles` leaves out the document at `path`. Each
    /// entry is a list of directories that hold a config and whether they hold its nearest
    /// config; those that enclose it are asked through [`Configure::enclosing_exclude_fn`].
    /// Each config's matcher is built once per run and role, in `fns`.
    fn excluded<'a>(
        &'a self,
        roles: &[(&[PathBuf], bool)],
        path: &Path,
        configs: &HashMap<PathBuf, String>,
        phase: Phase,
        fns: &mut HashMap<(PathBuf, bool), Option<ExcludeFn<'a>>>,
        layers: &mut Layers<'_>,
    ) -> Result<bool, Error> {
        for (dir, nearest) in roles
            .iter()
            .flat_map(|(dirs, nearest)| dirs.iter().map(move |d| (d, *nearest)))
        {
            let key = (dir.clone(), nearest);
            if let Entry::Vacant(slot) = fns.entry(key.clone()) {
                let config = config_text(configs, dir, true, phase);
                slot.insert(if nearest {
                    self.configure.exclude_fn(dir, config, layers)?
                } else {
                    self.configure.enclosing_exclude_fn(dir, config, layers)?
                });
            }
            let rel = path.strip_prefix(dir).unwrap_or(path);
            if fns[&key].as_ref().is_some_and(|excluded| excluded(rel)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Lint `docs` with one engine per distinct settings and engine key, as `slopvac lint`
    /// groups its files, and count the findings per rule.
    fn lint_groups(
        &self,
        base: &Path,
        docs: &[Doc],
        settings: Vec<DocumentSettings>,
        replaced: &HashMap<PathBuf, &str>,
        budget: Budget,
    ) -> Result<Vec<Finding>, Error> {
        // A document that its config excludes is never parsed or counted.
        let mut groups: BTreeMap<String, (Settings, String, Vec<usize>)> = BTreeMap::new();
        for (index, s) in settings.into_iter().enumerate() {
            if s.excluded {
                continue;
            }
            let name = format!("{:?}{}", s.settings, s.engine_key);
            groups
                .entry(name)
                .or_insert_with(|| (s.settings, s.engine_key, Vec::new()))
                .2
                .push(index);
        }
        // The terms files and blocklists that the engines read count against the run once
        // per file, however many engines read them and through whichever links. A link is
        // followed as lint follows it, so the cache is keyed by the file it reaches.
        let budget = RefCell::new(budget);
        let texts: RefCell<HashMap<PathBuf, Rc<TermsText>>> = RefCell::new(HashMap::new());
        let read = |path: &Path| -> Result<Rc<TermsText>, Error> {
            let key = std::fs::canonicalize(path).unwrap_or_else(|_| canonical_file(path));
            if let Some(text) = texts.borrow().get(&key) {
                return Ok(Rc::clone(text));
            }
            let label = self.configure.terms_label(path);
            let shown = label
                .clone()
                .unwrap_or_else(|| slopvac_fs::display_under_root(path, base));
            let text = match replaced.get(&key) {
                Some(text) => budget
                    .borrow_mut()
                    .check_text(path, Kind::Terms, text)
                    .map(|()| (*text).to_owned()),
                // As lint reads a terms file: nonblocking, so a FIFO or device is refused
                // before it can hang the run (policies.md, section 1).
                None => budget.borrow_mut().read_regular(&key, &shown, Kind::Terms),
            }
            .map_err(|e| match &label {
                Some(label) => e.labelled(label.clone()),
                None => e.at(path),
            })?;
            let text = Rc::new(TermsText::new(text));
            texts.borrow_mut().insert(key, Rc::clone(&text));
            Ok(text)
        };
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for (settings, key, indexes) in groups.into_values() {
            let engine = match self.configure.engine(&key, &settings, base, &read)? {
                Some(engine) => engine,
                None => Engine::new_shared(self.sets()?, settings).map_err(Error::LintEngine)?,
            };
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

#[cfg(test)]
#[cfg(unix)]
#[path = "lint_tests.rs"]
mod tests;
