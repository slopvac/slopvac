//! The content checks of `slopvac validate`: the terms files, blocklists and path-source
//! plugins that a config names, each read by the loader that a run uses for it.
//!
//! `slopvac-config` runs the checks through its [`ContentChecks`] hook, because those loaders
//! depend on it.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value as Json;
use slopvac_config::frontmatter::Read;
use slopvac_config::validate::{ContentChecks, Finding, TermList, TermsCheck, Warning};
use slopvac_config::{LoadedConfig, UpgradeHelp};
use slopvac_plugins::lock::{ConfiguredSource, SourceKind};

use slopvac_plugin_loader::SyncedError;

use crate::engine::plugin_sets::{ConfigKey, PluginSets};
use crate::errors::CliError;
use crate::lint_settings::{DocumentBlocks, DocumentLayers};
use crate::plugin_author::Loaded;
use crate::plugin_loader::LoadRefusal;

/// The loaders of a lint run, as `slopvac validate` checks the files a config names.
///
/// The rule catalogue that registers a document's genres loads on the first document of its
/// config that needs it, from that config, as `lint` loads the plugins of a per-config run
/// (config.md, section 1.3.5): the run builds the core catalogue once, and its plugin loads
/// share one rule-load budget and the plugin-sets limit. A catalogue that fails to load is
/// refused once for its config, as lint refuses it, and no document is checked against a
/// partial one.
pub(crate) struct RunLoaders {
    /// The directory the run shows paths relative to.
    cwd: std::path::PathBuf,
    /// The genre catalogues of the run, built on the first document that names a genre; the
    /// failure of the core catalogue otherwise.
    sets: OnceCell<Result<RefCell<PluginSets>, CliError>>,
    /// The configs whose catalogue failure is in the report already.
    refusals_reported: RefCell<BTreeSet<ConfigKey>>,
    /// The unreadable plugin stores that the config check reported already. The catalogue loads
    /// the same plugins, so it can fail with one of them again; a refusal is reported once.
    reported: RefCell<Vec<Unreadable>>,
    /// The help of a refusal for a file newer than this build.
    upgrade: UpgradeHelp,
    /// The compiled bytes the patterns of one settings group may take together:
    /// [`MAX_TERM_PATTERN_BYTES`](slopvac_engine::MAX_TERM_PATTERN_BYTES), and less in a test.
    term_pattern_bytes: usize,
    /// The identity of each terms file path the run resolved.
    identities: RefCell<HashMap<PathBuf, PathBuf>>,
    /// The check of each terms file the run read, by the file's identity. Every config and
    /// settings group that reads the file uses this one read.
    terms_checks: RefCell<HashMap<PathBuf, TermsChecked>>,
    /// The slow patterns the run has warned of, by file and entry.
    warned: RefCell<BTreeSet<slopvac_engine::TermPatternPlace>>,
}

/// A plugin store that could not be read: the plugin `id` that the config rooted at `root`
/// lists. The root and the id name the physical source, so the same id in two configs is two
/// sources.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unreadable {
    root: PathBuf,
    id: String,
}

impl RunLoaders {
    /// The loaders of a run in `cwd`, which refuse a file newer than this build with `upgrade`
    /// as the help.
    pub(crate) fn new(cwd: std::path::PathBuf, upgrade: UpgradeHelp) -> Self {
        Self {
            cwd,
            sets: OnceCell::new(),
            refusals_reported: RefCell::new(BTreeSet::new()),
            reported: RefCell::new(Vec::new()),
            upgrade,
            term_pattern_bytes: slopvac_engine::MAX_TERM_PATTERN_BYTES,
            identities: RefCell::new(HashMap::new()),
            terms_checks: RefCell::new(HashMap::new()),
            warned: RefCell::new(BTreeSet::new()),
        }
    }
}

/// How `validate` names the file a path leads to. Production passes [`file_identity`]; a test
/// counts the calls.
type ResolvePath<'a> = dyn Fn(&Path) -> PathBuf + 'a;

/// The path that `path` resolves to, or `path` when it does not resolve.
fn file_identity(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The `term-pattern-slow` warning of `slow`, rendered as `lint` renders a warning notice.
fn slow_warning(slow: &slopvac_engine::SlowTermPattern) -> Warning {
    let notice = slow.notice();
    Warning {
        file: slow.place.file.clone(),
        rendered: format!("warning[{}]: {}", notice.code, notice.message),
    }
}

/// A finding for `file`, rendered from `error`.
fn finding(file: String, error: &CliError, unreadable: bool) -> Finding {
    Finding {
        file,
        rendered: error.to_string(),
        unreadable,
    }
}

impl ContentChecks for RunLoaders {
    fn terms_file(&self, list: TermList, path: &Path, cwd: &Path) -> Option<Finding> {
        let checked = match list {
            TermList::Blocklists => crate::lint_terms::check_blocklist(path, cwd, &self.upgrade),
            TermList::Files => {
                crate::lint_terms::check_terms_file(path, cwd, &self.upgrade).map(drop)
            }
        };
        let (error, unreadable) = checked.err()?;
        Some(finding(
            crate::redact::shown_path(path, cwd),
            &error,
            unreadable,
        ))
    }

    /// Each of `listed` and each file that a lint reads for a settings group of `config`, the
    /// default `.slopvac/terms.toml` and the lists of `[[overrides]]` included, read once per
    /// run. A file is refused as a lint refuses it, and the files of each group are refused at
    /// the first file that takes them past
    /// [`MAX_GROUP_TERM_PATTERNS`](slopvac_engine::MAX_GROUP_TERM_PATTERNS) or past
    /// [`MAX_TERM_PATTERN_BYTES`](slopvac_engine::MAX_TERM_PATTERN_BYTES) of compiled
    /// patterns, counted from the same loads. A file that does not load counts no pattern: its
    /// own finding reports it. The patterns of the plugins' terms files are counted only by a
    /// lint. Each pattern with a
    /// slow shape is a `term-pattern-slow` warning, once per run.
    fn terms_files(&self, config: &LoadedConfig, listed: &[&Path], cwd: &Path) -> TermsCheck {
        let read = &slopvac_terms::TermsFile::load;
        self.terms_files_reading(config, listed, cwd, read, &file_identity)
    }

    /// Each `[[plugins]]` entry whose source is a directory in the project, loaded in place as
    /// `plugins validate` loads it. Any other source is a sync input, not a project file, and
    /// is not checked.
    fn plugins(&self, config: &LoadedConfig, cwd: &Path) -> Vec<Finding> {
        let Some(Json::Array(entries)) = config.project_value(&["plugins"]) else {
            return Vec::new();
        };
        let root = &config.root;
        let declaring_dir = crate::run::plugins_dir(Some(config), root);
        let declaring_file = crate::redact::shown_path(&declaring_dir, cwd);
        let invalid = |message: String| {
            let error = crate::run::plugin_config_invalid(message);
            finding(declaring_file.clone(), &error, false)
        };
        let mut out = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let Some(id) = entry.get("id").and_then(Json::as_str) else {
                continue;
            };
            let plugin = match slopvac_plugins::config_id(index + 1, id) {
                Ok(plugin) => plugin,
                Err(message) => {
                    out.push(invalid(message));
                    continue;
                }
            };
            let text = entry.get("source").and_then(Json::as_str).unwrap_or("");
            let source = match slopvac_plugins::config_source(id, text, root, &declaring_dir) {
                Ok(ConfiguredSource::Named(source)) => source,
                // A path out of the project names no project directory; sync refuses it.
                Ok(_) => continue,
                Err(message) => {
                    out.push(invalid(message));
                    continue;
                }
            };
            let SourceKind::Path(rel) = source.kind() else {
                continue;
            };
            let dir = match slopvac_plugins::sync::in_place_dir(root, &plugin, rel) {
                Ok(Some(dir)) => dir,
                // Not a directory: an archive in the project, or nothing yet.
                Ok(None) => continue,
                // A path that cannot be read, has a link or leaves the root is refused with the
                // code and text that lint gives it, and exits 2 as lint does: each is a read
                // refusal (policies.md, section 1.9).
                Err(e) => {
                    let refusal = LoadRefusal::Synced(SyncedError::StoreUnreadable {
                        id: plugin.to_string(),
                        source: Box::new(e),
                    });
                    let error = CliError::escaping(refusal.code(), &refusal.to_string());
                    self.reported.borrow_mut().push(Unreadable {
                        root: root.clone(),
                        id: plugin.to_string(),
                    });
                    out.push(finding(declaring_file.clone(), &error, true));
                    continue;
                }
            };
            let shown = crate::redact::shown_path(&dir, cwd);
            match crate::plugin_author::load(&dir, cwd) {
                Ok(Loaded::Plugin(_)) => {}
                Ok(Loaded::Invalid(error)) => out.push(finding(shown, &error, false)),
                Err(error) => out.push(finding(shown, &error, true)),
            }
        }
        out
    }

    /// The checks that `lint` runs on `config` against its catalogue before it lints a
    /// document: the core catalogue for a config that lists no plugin, which is the catalogue
    /// `lint` uses for it. The run does not load the plugins of any other config for this, so
    /// only its keys qualified with `core:` are checked, as `lint` checks a config that no
    /// input reaches. A catalogue that does not load is refused by the document checks.
    fn settings(&self, config: &LoadedConfig, cwd: &Path) -> Vec<Finding> {
        let Ok(sets) = self
            .sets
            .get_or_init(|| PluginSets::for_genres(self.upgrade()).map(RefCell::new))
        else {
            return Vec::new();
        };
        let sets = sets.borrow();
        let checked = match sets.for_validation(config) {
            Some(Ok((_, catalog))) => crate::lint_settings::validate_from(config, catalog, cwd)
                .map_err(|located| located.error)
                .and_then(|_| crate::lint_settings::check_genre_blocks(config, catalog)),
            Some(Err(_)) => Ok(()),
            None => crate::lint_settings::validate_core_keys(
                config,
                sets.first(),
                &mut crate::lint_settings::ReportedRenames::default(),
            )
            .map(drop),
        };
        let Err(error) = checked else {
            return Vec::new();
        };
        let shown = config
            .files
            .first()
            .and_then(|file| file.resolved.as_deref())
            .map_or_else(
                || crate::redact::shown_path(&config.root, cwd),
                |path| crate::redact::shown_path(path, cwd),
            );
        vec![finding(shown, &error, false)]
    }

    /// Whether `file` has front matter in the format `lint` gives it: the engine's file kind of
    /// its name, as written. A standalone HTML document has none.
    fn upgrade(&self) -> UpgradeHelp {
        self.upgrade.clone()
    }

    fn has_front_matter(&self, file: &Path) -> bool {
        let name = file
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        slopvac_engine::discover::FileKind::from_file_name(&name)
            != Some(slopvac_engine::discover::FileKind::Html)
    }

    /// The genre that a document names, checked as lint checks it (`check_genre`): against the
    /// built-in genres and those of the plugins that `config`, the document's config, lists.
    /// The other refusals of the document's front matter belong to lint.
    fn document_genre(
        &self,
        config: Option<&LoadedConfig>,
        file: &Path,
        front_matter: &Read,
        directives: &Read,
    ) -> Option<Finding> {
        let blocks = DocumentBlocks {
            front_matter: front_matter.clone(),
            directives: directives.clone(),
        };
        blocks.declared_genre()?;
        let shown = crate::redact::shown_path(file, &self.cwd);
        let key = ConfigKey::of(config);
        let sets = match self
            .sets
            .get_or_init(|| PluginSets::for_genres(self.upgrade()).map(RefCell::new))
        {
            Ok(sets) => sets,
            Err(error) => {
                return self
                    .refusals_reported
                    .borrow_mut()
                    .insert(key)
                    .then(|| finding(shown, error, true));
            }
        };
        let cwd = &self.cwd;
        sets.borrow_mut()
            .prepare(config, &|p| crate::redact::shown_path(p, cwd));
        let sets = sets.borrow();
        let catalog = match sets.of(config) {
            Ok((_, catalog)) => catalog,
            // The refusal belongs to the config, not to a document: one finding, from the
            // first document of the config that needs the catalogue.
            Err(error) => {
                let unreadable = config
                    .zip(sets.unreadable(config))
                    .map(|(c, id)| Unreadable {
                        root: c.root.clone(),
                        id: id.to_owned(),
                    });
                let reported = unreadable
                    .as_ref()
                    .is_some_and(|u| self.reported.borrow().contains(u));
                return (!reported && self.refusals_reported.borrow_mut().insert(key))
                    .then(|| finding(shown, &error, true));
            }
        };
        let none = LoadedConfig::without_files(self.cwd.clone());
        let (loaded, rel) = if let Some(config) = config {
            let resolved = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
            let rel = resolved
                .strip_prefix(&config.root)
                .map_or(resolved.clone(), Path::to_path_buf);
            (config, rel)
        } else {
            (&none, file.to_path_buf())
        };
        let layers = DocumentLayers::from_blocks(&blocks);
        let resolved = crate::lint_settings::resolve(loaded, &rel, &layers, catalog.presets());
        let error = crate::lint_settings::check_genre(&resolved, catalog).err()?;
        Some(finding(shown, &error, false))
    }
}

impl RunLoaders {
    /// [`ContentChecks::terms_files`] with each file read by `read`, once per run.
    fn terms_files_reading(
        &self,
        config: &LoadedConfig,
        listed: &[&Path],
        cwd: &Path,
        read_terms: &crate::lint_terms::ReadTerms<'_>,
        resolve_path: &ResolvePath<'_>,
    ) -> TermsCheck {
        // A missing file is the config's own problem, which `slopvac-config` reports at its key.
        let mut groups = crate::lint_terms::config_terms_groups(config);
        for group in &mut groups {
            group.retain(|path| {
                !std::fs::metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            });
        }
        let mut paths: Vec<&Path> = listed.to_vec();
        let mut taken: HashSet<PathBuf> = listed
            .iter()
            .map(|p| self.identity(p, resolve_path))
            .collect();
        for path in groups.iter().flatten() {
            if taken.insert(self.identity(path, resolve_path)) {
                paths.push(path);
            }
        }
        let mut out = TermsCheck::default();
        for path in paths {
            match self.checked_terms(path, cwd, read_terms, resolve_path) {
                Ok(checked) => {
                    let mut warned = self.warned.borrow_mut();
                    let fresh = checked
                        .slow
                        .iter()
                        .filter(|s| warned.insert(s.place.clone()));
                    out.warnings.extend(fresh.map(slow_warning));
                }
                Err((error, unreadable)) => out.findings.push(finding(
                    crate::redact::shown_path(path, cwd),
                    &error,
                    unreadable,
                )),
            }
        }
        for group in &groups {
            if let Some(refused) = self.past_group_limits(group, cwd, read_terms, resolve_path)
                && !out.findings.contains(&refused)
            {
                out.findings.push(refused);
            }
        }
        out
    }

    /// The identity of `path`, from `resolve_path` once per run.
    fn identity(&self, path: &Path, resolve_path: &ResolvePath<'_>) -> PathBuf {
        self.identities
            .borrow_mut()
            .entry(path.to_path_buf())
            .or_insert_with(|| resolve_path(path))
            .clone()
    }

    /// The check of the terms file at `path`, from the run's one read of the file.
    fn checked_terms(
        &self,
        path: &Path,
        cwd: &Path,
        read_terms: &crate::lint_terms::ReadTerms<'_>,
        resolve_path: &ResolvePath<'_>,
    ) -> TermsChecked {
        let identity = self.identity(path, resolve_path);
        if let Some(done) = self.terms_checks.borrow().get(&identity) {
            return done.clone();
        }
        let done =
            crate::lint_terms::check_terms_file_reading(path, cwd, &self.upgrade, read_terms).map(
                |set| TermsSummary {
                    sizes: set.compiled_sizes().collect(),
                    slow: set.slow().to_vec(),
                },
            );
        self.terms_checks
            .borrow_mut()
            .insert(identity, done.clone());
        done
    }

    /// The refusal of the first file of `group` that takes the group past
    /// [`MAX_GROUP_TERM_PATTERNS`](slopvac_engine::MAX_GROUP_TERM_PATTERNS) or past the byte
    /// budget of the compiled patterns, each pattern checked against both in rank order as a
    /// lint compiles it, from the run's reads. A file that does not load counts no pattern: its
    /// own finding reports it.
    fn past_group_limits(
        &self,
        group: &[PathBuf],
        cwd: &Path,
        read_terms: &crate::lint_terms::ReadTerms<'_>,
        resolve_path: &ResolvePath<'_>,
    ) -> Option<Finding> {
        let limit = slopvac_engine::MAX_GROUP_TERM_PATTERNS;
        let byte_limit = self.term_pattern_bytes;
        let mut count = 0;
        let mut bytes = 0_usize;
        for path in group {
            let Ok(checked) = self.checked_terms(path, cwd, read_terms, resolve_path) else {
                continue;
            };
            for size in checked.sizes {
                let pattern = count + 1;
                bytes = bytes.saturating_add(size);
                let refused = if pattern > limit {
                    slopvac_engine::EngineError::TermPatternCount { limit, pattern }
                } else if bytes > byte_limit {
                    slopvac_engine::EngineError::TermPatternBytes {
                        limit: byte_limit,
                        pattern,
                    }
                } else {
                    count = pattern;
                    continue;
                };
                let error = crate::lint_terms::engine_unavailable(refused.to_string());
                return Some(finding(crate::redact::shown_path(path, cwd), &error, false));
            }
        }
        None
    }
}

/// The check of one terms file: its compiled sizes, or its refusal with whether the read itself failed.
type TermsChecked = Result<TermsSummary, (CliError, bool)>;

/// What the check of one terms file keeps for the run: the compiled size of each pattern, and
/// the patterns with a slow shape.
#[derive(Clone)]
struct TermsSummary {
    sizes: Vec<usize>,
    slow: Vec<slopvac_engine::SlowTermPattern>,
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]
mod tests;
