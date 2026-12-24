//! The content checks of `slopvac validate`: the terms files, blocklists and path-source
//! plugins that a config names, each read by the loader that a run uses for it.
//!
//! `slopvac-config` runs the checks through its [`ContentChecks`] hook, because those loaders
//! depend on it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::Value as Json;
use slopvac_config::frontmatter::Read;
use slopvac_config::validate::{ContentChecks, Finding, TermList};
use slopvac_config::{LoadedConfig, UpgradeHelp};
use slopvac_plugins::lock::{ConfiguredSource, SourceKind};

use slopvac_plugin_loader::SyncedError;

use crate::errors::CliError;
use crate::lint_settings::{DocumentBlocks, DocumentLayers};
use crate::plugin_author::Loaded;
use crate::plugin_loader::LoadRefusal;
use crate::engine::plugin_sets::ConfigKey;
use crate::rule_catalog::{Catalog, Purpose, RunPlugins};

/// The loaders of a lint run, as `slopvac validate` checks the files a config names.
///
/// The rule catalogue that registers a document's genres loads on the first document of its
/// config that needs it, from that config, as `lint` loads the plugins of a data-plugin run
/// (config.md, section 1.3.5). A catalogue that fails to load is refused once for its config,
/// as lint refuses it, and no document is checked against a partial one.
pub(crate) struct RunLoaders {
    /// The directory the run shows paths relative to.
    cwd: std::path::PathBuf,
    /// The genre catalogue of each config, by its nearest config file.
    catalogs: RefCell<BTreeMap<ConfigKey, Rc<GenreCatalog>>>,
    /// The configs whose catalogue failure is in the report already.
    refusals_reported: RefCell<BTreeSet<ConfigKey>>,
    /// The unreadable plugin stores that the config check reported already. The catalogue loads
    /// the same plugins, so it can fail with one of them again; a refusal is reported once.
    reported: RefCell<Vec<Unreadable>>,
    /// The help of a refusal for a file newer than this build.
    upgrade: UpgradeHelp,
}

/// A plugin store that could not be read: the plugin `id` that the config rooted at `root`
/// lists. The root and the id name the physical source, so the same id in two configs is two
/// sources.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unreadable {
    root: PathBuf,
    id: String,
}

/// The genre catalogue of one config, or why it did not load.
type GenreCatalog = Result<Catalog, Box<CatalogFailure>>;

/// Why the catalogue of the run did not load.
struct CatalogFailure {
    error: CliError,
    /// The unreadable store behind it, when that is the cause.
    unreadable: Option<Unreadable>,
}

impl RunLoaders {
    /// The loaders of a run in `cwd`, which refuse a file newer than this build with `upgrade`
    /// as the help.
    pub(crate) fn new(cwd: std::path::PathBuf, upgrade: UpgradeHelp) -> Self {
        Self {
            cwd,
            catalogs: RefCell::new(BTreeMap::new()),
            refusals_reported: RefCell::new(BTreeSet::new()),
            reported: RefCell::new(Vec::new()),
            upgrade,
        }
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
        let blocklist = list == TermList::Blocklists;
        let (error, unreadable) =
            crate::lint_terms::check_file(path, blocklist, cwd, &self.upgrade).err()?;
        Some(finding(
            crate::redact::shown_path(path, cwd),
            &error,
            unreadable,
        ))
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
            let pack = match slopvac_plugins::config_id(index + 1, id) {
                Ok(pack) => pack,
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
            let dir = match slopvac_plugins::sync::in_place_dir(root, &pack, rel) {
                Ok(Some(dir)) => dir,
                // Not a directory: an archive in the project, or nothing yet.
                Ok(None) => continue,
                // A path that cannot be read, has a link or leaves the root is refused with the
                // code and text that lint gives it, and exits 2 as lint does: each is a read
                // refusal (policies.md, section 1.9).
                Err(e) => {
                    let refusal = LoadRefusal::Synced(SyncedError::StoreUnreadable {
                        id: pack.to_string(),
                        source: Box::new(e),
                    });
                    let error = CliError::escaping(refusal.code(), &refusal.to_string());
                    self.reported.borrow_mut().push(Unreadable {
                        root: root.clone(),
                        id: pack.to_string(),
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
        let loaded = Rc::clone(
            self.catalogs
                .borrow_mut()
                .entry(key.clone())
                .or_insert_with(|| Rc::new(load_catalog(config, self.upgrade()))),
        );
        let catalog = match loaded.as_ref() {
            Ok(catalog) => catalog,
            // The refusal belongs to the config, not to a document: one finding, from the
            // first document of the config that needs the catalogue.
            Err(failure) => {
                let reported = failure
                    .unreadable
                    .as_ref()
                    .is_some_and(|u| self.reported.borrow().contains(u));
                return (!reported && self.refusals_reported.borrow_mut().insert(key))
                    .then(|| finding(shown, &failure.error, true));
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

/// The genre catalogue of a document under `root`, its config, with the synced plugins that it
/// lists. A plugin terms file newer than this build is refused with `upgrade` as the help. No
/// route is checked and no hook runs: the load reads no `[formats]` and no `[hooks]`.
fn load_catalog(
    root: Option<&LoadedConfig>,
    upgrade: UpgradeHelp,
) -> Result<Catalog, Box<CatalogFailure>> {
    // Only the genres are read: a `[formats]` mapping is a binary-routing setting, which a
    // genre check has no part in.
    let plugins = RunPlugins::of(root)
        .map_err(|error| {
            Box::new(CatalogFailure {
                error,
                unreadable: None,
            })
        })?
        .without_formats()
        .with_upgrade(upgrade);
    Catalog::load_with_typed(
        &plugins,
        &crate::lint_settings::declared_contexts(),
        Purpose::Describe,
    )
    .map_err(|refused| {
        Box::new(CatalogFailure {
            unreadable: root.zip(refused.unreadable).map(|(c, id)| Unreadable {
                root: c.root.clone(),
                id,
            }),
            error: *refused.error,
        })
    })
}
