//! The files that `slopvac terms suggest` reads for one `PATHS` operand.
//!
//! A directory is walked as `slopvac lint` walks it: the same discovery, so the same skipped
//! directories, symlink rule and prose file types. Each file found then follows its own nearest
//! config, as in `lint`: that config's `exclude` drops it, and a config that does not load stops
//! the run unless the config above it excludes the file. Under `--config`, every file follows
//! that config alone, as in `lint --config`: no nested config is read, so one that does not load
//! stops nothing and its `exclude` drops no file. Any other operand is read as the one file it
//! names: it does not go through discovery, so a quoted glob is not expanded.
//!
//! The same config gives each document the terms files that `lint` reads for it
//! ([`Walk::dictionary_of`]), with the `[[overrides]]` blocks that match it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use slopvac_config::load::BlockKind;
use slopvac_config::{ConfigError, Discovery, LoadedConfig, WalkPruner};
use slopvac_engine::discover::{Options, Selection, discover};
use slopvac_terms::TermsError;
use slopvac_terms::cli::{SuggestFile, resolve_document};

use crate::cli_messages::IoMessage;
use crate::errors::CliError;

/// How the operands of one `terms suggest` run find their files: one config discovery for the
/// run, so a config is read once, and the first config failure, which the caller reports in
/// place of the terms error that stops the run.
pub(super) struct Walk<'a> {
    root: &'a Path,
    discovery: Discovery<'a>,
    /// The `--config` file, which every file follows in place of its nearest config.
    explicit: Option<Arc<LoadedConfig>>,
    failure: RefCell<Option<CliError>>,
    /// The default terms file that `suggest --accept` changes, when every file it reads must
    /// read that file.
    dictionary: Option<PathBuf>,
    /// The files of each operand already expanded, so a check before the run walks it once.
    expanded: RefCell<HashMap<String, Vec<SuggestFile>>>,
}

impl<'a> Walk<'a> {
    /// The walk of a run in `root`, under `explicit`, the `--config` file, when it is given.
    pub(super) fn new(
        root: &'a Path,
        discovery: Discovery<'a>,
        explicit: Option<Arc<LoadedConfig>>,
    ) -> Self {
        Self {
            root,
            discovery,
            explicit,
            failure: RefCell::new(None),
            dictionary: None,
            expanded: RefCell::new(HashMap::new()),
        }
    }

    /// Refuse every file whose config does not read `dictionary`, the default terms file that
    /// an implicit `suggest --accept` changes: a term accepted there would not reach its lint.
    pub(super) fn accepting_into(mut self, dictionary: PathBuf) -> Self {
        self.dictionary = Some(dictionary);
        self
    }

    /// The config failure that stopped the run, if one did.
    pub(super) fn failure(self) -> Option<CliError> {
        self.failure.into_inner()
    }

    /// The config failure that stopped the run so far, taken out of the walk.
    pub(super) fn take_failure(&self) -> Option<CliError> {
        self.failure.borrow_mut().take()
    }

    /// The files of `operand`, named as discovery builds them from the operand. An operand
    /// expands once; a second call returns the same files.
    pub(super) fn expand(&self, operand: &str) -> Result<Vec<SuggestFile>, TermsError> {
        if let Some(files) = self.expanded.borrow().get(operand) {
            return Ok(files.clone());
        }
        let files = self.expand_once(operand)?;
        self.expanded
            .borrow_mut()
            .insert(operand.to_owned(), files.clone());
        Ok(files)
    }

    fn expand_once(&self, operand: &str) -> Result<Vec<SuggestFile>, TermsError> {
        let target = self
            .root
            .join(slopvac_engine::discover::resolve_target(Path::new(operand)));
        if !target.is_dir() {
            let file = SuggestFile::given(self.root, operand)?;
            self.reads_dictionary(&file.resolved, Path::new(operand))?;
            return Ok(vec![file]);
        }
        let mut options = Options::default().with_selection(Selection::Prose);
        if let Some(config) = &self.explicit {
            options = options.with_pruner(WalkPruner::new().with_config(Arc::clone(config)));
        }
        let found = discover(&[operand], options)
        .map_err(|e| TermsError::Io {
            path: operand.to_owned(),
            message: e.to_string(),
        })?;
        let mut files = Vec::new();
        for file in found.files {
            // One resolution: the exclude, the dictionary and the read take the same file.
            let resolved = resolve_document(self.root, &file.path)?;
            if self.excluded(&resolved)? {
                continue;
            }
            self.reads_dictionary(&resolved, &file.path)?;
            files.push(SuggestFile {
                shown: slopvac_sanitize::line(&file.path.to_string_lossy()),
                path: file.path,
                resolved,
            });
        }
        Ok(files)
    }

    /// The config that `file`, resolved by [`resolve_document`], follows: the `--config` file,
    /// else its nearest config. A config that does not load is kept for the caller and stops
    /// the run.
    fn config_of(&self, file: &Path) -> Result<Option<Arc<LoadedConfig>>, TermsError> {
        if let Some(explicit) = &self.explicit {
            return Ok(Some(Arc::clone(explicit)));
        }
        self.discovery
            .nearest(&config_dir(self.root, &self.root.join(file)))
            .map_err(|err| self.stop(&err))
    }

    /// Keep the failure of `err` for the caller, and the terms error that stops the run.
    fn stop(&self, err: &ConfigError) -> TermsError {
        let shown = err.to_string();
        self.failure
            .borrow_mut()
            .get_or_insert_with(|| crate::engine::config_error(err, self.root));
        failed(err, shown)
    }

    /// The terms files that `lint` reads for the document `file`, resolved by
    /// [`resolve_document`], and whether each must exist: the files its config, with the
    /// `[[overrides]]` that match it, lists, else that config's default file, skipped when it is
    /// missing. A file under no config reads none. A config that does not load stops the run.
    /// The path is not resolved again, so the caller reads the file whose dictionary this is.
    pub(super) fn dictionary_of(&self, file: &Path) -> Result<(Vec<PathBuf>, bool), TermsError> {
        let Some(config) = self.config_of(file)? else {
            return Ok((Vec::new(), false));
        };
        Ok(dictionary(&config, &self.root.join(file)))
    }

    /// Stop the run, keeping the refusal for the caller, when the dictionary of
    /// [`Walk::accepting_into`] is set and `resolved`, the file `named` resolved by
    /// [`resolve_document`], does not read it: its config lists other terms files, or has
    /// another root, or there is none. The refusal names `named`. A config that does not load
    /// stops the run as [`Walk::excluded`] stops it.
    fn reads_dictionary(&self, resolved: &Path, named: &Path) -> Result<(), TermsError> {
        let Some(dictionary) = &self.dictionary else {
            return Ok(());
        };
        let same = |path: &Path| {
            path == dictionary
                || std::fs::canonicalize(path).ok() == std::fs::canonicalize(dictionary).ok()
                    && path.exists()
        };
        if self
            .dictionary_of(resolved)?
            .0
            .iter()
            .any(|path| same(path))
        {
            return Ok(());
        }
        let shown = |path: &Path| crate::redact::shown_path(path, self.root);
        let refusal = IoMessage::usage(&IoMessage::TermsAcceptOtherDictionary {
            file: shown(&self.root.join(named)),
            dictionary: shown(dictionary),
        });
        self.failure.borrow_mut().get_or_insert(refusal);
        Err(TermsError::Io {
            path: named.display().to_string(),
            message: String::new(),
        })
    }

    /// Whether the nearest config of `file`, resolved by [`resolve_document`], excludes it. A
    /// config that does not load excludes the file only when the config above it does;
    /// otherwise its failure is kept for the caller and the run stops.
    fn excluded(&self, file: &Path) -> Result<bool, TermsError> {
        let absolute = self.root.join(file);
        if let Some(explicit) = &self.explicit {
            return Ok(excludes(explicit, &absolute));
        }
        let dir = config_dir(self.root, &absolute);
        match self.discovery.nearest(&dir) {
            Ok(None) => Ok(false),
            Ok(Some(config)) => Ok(excludes(&config, &absolute)),
            Err(err) => {
                if self.excluded_by_enclosing(&dir, &absolute) {
                    return Ok(true);
                }
                let shown = err.to_string();
                self.failure
                    .borrow_mut()
                    .get_or_insert_with(|| crate::engine::config_error(&err, self.root));
                Err(failed(&err, shown))
            }
        }
    }

    /// Whether the config that encloses the failed nearest config of `dir` excludes `absolute`,
    /// as `lint` decides it for a config that does not load.
    fn excluded_by_enclosing(&self, dir: &Path, absolute: &Path) -> bool {
        let nearest = match self.discovery.nearest_path(dir) {
            Ok(Some(nearest)) => nearest,
            Err(err) => match err.source_file() {
                Some(file) => file.to_path_buf(),
                None => return false,
            },
            Ok(None) => return false,
        };
        self.discovery
            .enclosing_excluded_by(&nearest, absolute)
            .is_some()
    }
}

/// The terms files that `lint` reads for the file at `absolute` under `config`, and whether each
/// must exist: [`crate::lint_terms::inputs`] of the settings that `lint` resolves for it, with
/// the `[[overrides]]` blocks that match it, or the default file, skipped when it is missing,
/// when no layer sets `terms.files`.
pub(super) fn dictionary(config: &LoadedConfig, absolute: &Path) -> (Vec<PathBuf>, bool) {
    let rel = absolute.strip_prefix(&config.root).unwrap_or(absolute);
    let resolved = crate::lint_settings::resolve(
        config,
        rel,
        &crate::lint_settings::DocumentLayers::default(),
        crate::lint_settings::presets(),
    );
    if resolved.get(&["terms", "files"]).is_none() {
        return (
            vec![config.root.join(slopvac_terms::cli::DEFAULT_FILE)],
            false,
        );
    }
    (
        crate::lint_terms::inputs(&resolved, config.project_root()).files,
        true,
    )
}

/// The first `[[overrides]]` or `[[genres]]` block of `config` that sets `terms.files`, as the
/// file that holds it, when it is on disk, its kind as the refusal names it, and its `files`
/// patterns joined by `, `.
pub(super) fn scoped_dictionary(
    config: &LoadedConfig,
) -> Option<(Option<PathBuf>, &'static str, String)> {
    config.files.iter().find_map(|file| {
        file.blocks
            .iter()
            .find(|block| {
                block.settings.iter().any(|s| {
                    s.path.first().is_some_and(|k| k == "terms")
                        && s.path.get(1).is_some_and(|k| k == "files")
                })
            })
            .map(|block| {
                let kind = match block.kind {
                    BlockKind::Override => "an [[overrides]] block",
                    BlockKind::Genre => "a [[genres]] block",
                };
                (file.resolved.clone(), kind, block.files.join(", "))
            })
    })
}

/// Whether `config` excludes the file at `absolute`. A file outside its root is not excluded by
/// its own `exclude`, only by that of an enclosing config, as `lint` decides it.
fn excludes(config: &slopvac_config::LoadedConfig, absolute: &Path) -> bool {
    let rel = absolute.strip_prefix(&config.root).unwrap_or(absolute);
    config.is_excluded(rel)
}

/// The directory whose nearest config applies to the file at `absolute`, resolved by
/// [`resolve_document`]: the same path that the dictionary and the exclude check use, so one
/// file picks one config.
fn config_dir(root: &Path, absolute: &Path) -> PathBuf {
    match absolute.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => root.to_path_buf(),
    }
}

/// The terms error that stops the run for a config failure. The caller reports the config
/// failure itself, so this one is never shown.
fn failed(err: &ConfigError, message: String) -> TermsError {
    TermsError::Io {
        path: err
            .source_file()
            .map_or_else(String::new, |p| p.display().to_string()),
        message,
    }
}
